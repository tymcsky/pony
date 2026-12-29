use std::{collections::VecDeque, path::Path, time::Duration};

use async_trait::async_trait;
use pony_protocol::{Item, ItemKind, ToolStatus, model::Block, model::Role};
use pony_providers::{
    ErrorKind, ModelReply, ModelRequest, Provider, ProviderError, Stop, StreamPart,
};
use pony_tools::{Shell, builtin, paths};
use serde_json::{Value, json};
use tokio::{sync::mpsc::UnboundedSender, time::timeout};

use super::*;
use crate::{
    Rules, UseSkill,
    hooks::{Hook, HookEvent},
};

/// What the scripted model does with one request.
pub enum Step {
    Say(&'static str),
    Call(Vec<(&'static str, Value)>),
    Stop(Stop, Vec<Block>),
    /// Sends some thoughts and then never finishes.
    Ponder(String),
    /// Sends some text and then never finishes.
    Hang(&'static str),
    Fail(bool),
    /// The server answers with an error.
    Refuse(&'static str),
    /// Takes a moment to answer.
    Late(&'static str),
    /// Answers once this many requests came to the same point.
    Meet(Arc<tokio::sync::Barrier>, &'static str),
}

#[derive(Default)]
pub struct Script {
    pub steps: Mutex<VecDeque<Step>>,
    /// The steps for conversations whose first message contains a text.
    pub roles: Mutex<Vec<(&'static str, VecDeque<Step>)>>,
    /// What the server says about how much it does at once.
    pub slots: Option<usize>,
    /// Whether it can end the thoughts of a model, as llama-server does.
    pub limits_thinking: std::sync::atomic::AtomicBool,
    /// What the server says about pictures.
    pub sees: Mutex<Option<bool>>,
    pub requests: Mutex<Vec<Vec<Message>>>,
    /// The system prompt and the names of the tools in each request.
    pub offers: Mutex<Vec<(String, Vec<String>)>>,
    /// Whether each request had to be answered with a call.
    pub had_to_call: Mutex<Vec<bool>>,
    /// What the server says about the model that it has loaded.
    pub model_file: Option<String>,
    /// How many late answers are being written now, and how many there were at most.
    pub late: Mutex<(usize, usize)>,
}

#[async_trait]
impl Provider for Script {
    fn name(&self) -> &str {
        "script"
    }

    async fn check(&self, _: &str) -> Result<(), ProviderError> {
        Ok(())
    }

    async fn context_size(&self, model: &str) -> Option<u64> {
        let size = model.strip_prefix("size-");
        size.or(model.strip_prefix("true-size-"))?.parse().ok()
    }

    async fn model_file(&self) -> Option<String> {
        self.model_file.clone()
    }

    async fn parallel_requests(&self) -> Option<usize> {
        self.slots
    }

    async fn sees_images(&self, _: &str) -> Option<bool> {
        *self.sees.lock().unwrap()
    }

    fn limits_thinking(&self) -> bool {
        self.limits_thinking
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    async fn send(
        &self,
        request: ModelRequest<'_>,
        parts: &UnboundedSender<StreamPart>,
    ) -> Result<ModelReply, ProviderError> {
        let count = {
            let mut requests = self.requests.lock().unwrap();
            requests.push(request.messages.to_vec());
            requests.len()
        };
        let names = request.tools.iter().map(|tool| tool.name.clone());
        let offer = (request.system.to_owned(), names.collect());
        self.had_to_call
            .lock()
            .unwrap()
            .push(request.tuning.must_call);
        self.offers.lock().unwrap().push(offer);
        let first = request.messages[0].text();
        let step = {
            let mut roles = self.roles.lock().unwrap();
            match roles.iter_mut().find(|(text, _)| first.contains(text)) {
                Some((_, steps)) => steps.pop_front(),
                None => self.steps.lock().unwrap().pop_front(),
            }
        };
        let (content, stop) = match step.expect("the script has no step left") {
            Step::Say(text) => {
                parts.send(StreamPart::Text(text.into())).unwrap();
                (vec![Block::Text { text: text.into() }], Stop::EndTurn)
            }
            Step::Call(calls) => {
                let calls = calls.into_iter().enumerate();
                let blocks = calls.map(|(index, (name, input))| Block::ToolUse {
                    id: format!("call-{count}-{index}"),
                    name: name.into(),
                    input,
                });
                (blocks.collect(), Stop::ToolUse)
            }
            Step::Meet(barrier, text) => {
                barrier.wait().await;
                parts.send(StreamPart::Text(text.into())).unwrap();
                (vec![Block::Text { text: text.into() }], Stop::EndTurn)
            }
            Step::Late(text) => {
                {
                    let mut late = self.late.lock().unwrap();
                    late.0 += 1;
                    late.1 = late.1.max(late.0);
                }
                tokio::time::sleep(std::time::Duration::from_millis(100)).await;
                self.late.lock().unwrap().0 -= 1;
                (vec![Block::Text { text: text.into() }], Stop::EndTurn)
            }
            Step::Stop(stop, content) => (content, stop),
            Step::Ponder(text) => {
                parts.send(StreamPart::Reasoning(text)).unwrap();
                std::future::pending().await
            }
            Step::Hang(text) => {
                parts.send(StreamPart::Text(text.into())).unwrap();
                std::future::pending().await
            }
            Step::Refuse(message) => {
                return Err(ProviderError {
                    kind: ErrorKind::InvalidRequest,
                    message: message.into(),
                    too_long: false,
                    retryable: false,
                });
            }
            Step::Fail(retryable) => {
                parts.send(StreamPart::Text("half a rep".into())).unwrap();
                return Err(ProviderError {
                    kind: ErrorKind::Connection,
                    message: "lost".into(),
                    too_long: false,
                    retryable,
                });
            }
        };
        let len = |message: &Message| {
            let blocks = message.content.iter().map(|block| match block {
                Block::Text { text }
                | Block::Reasoning { text }
                | Block::ToolResult { text, .. } => text.len(),
                _ => 0,
            });
            blocks.sum::<usize>() + pictures::count(&message.content) * 6_000
        };
        let input = match request.model.starts_with("true-") {
            true => request.messages.iter().map(len).sum::<usize>() as u64 / 4,
            false => 1_000_000,
        };
        Ok(ModelReply {
            message: Message {
                role: Role::Assistant,
                content,
                raw: None,
            },
            stop,
            usage: Usage {
                input,
                ..Usage::default()
            },
            model: request.model.into(),
        })
    }
}

pub struct Fixture {
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
    pub script: Arc<Script>,
}

impl Fixture {
    pub fn new(steps: Vec<Step>) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("a.txt"), "one\n").unwrap();
        std::fs::write(root.join("b.txt"), "two\n").unwrap();
        let script = Script::default();
        script.steps.lock().unwrap().extend(steps);
        Fixture {
            root: paths::canonical(&root).unwrap(),
            dir,
            script: Arc::new(script),
        }
    }

    pub fn config(&self) -> ThreadConfig {
        let shell = Shell::detect();
        let home = self.dir.path().join("home");
        ThreadConfig {
            version: "1.2.3 (abc)".into(),
            server: Server {
                provider: self.script.clone(),
                lane: Arc::default(),
            },
            other_servers: OtherServers::new(),
            store: Store::new(home.join("sessions")),
            model: "claude-opus-5-6".into(),
            effort: Effort::Medium,
            tools: builtin(&shell, None),
            gate: Arc::new(Gate::new(
                self.root.clone(),
                home.clone(),
                shell.kind,
                Rules::default(),
            )),
            checkpoints: Checkpoints::new(
                &paths::canonical(self.dir.path()).unwrap().join("home"),
                &self.root,
            ),
            home,
            context: ToolContext::new(self.root.clone(), shell, vec![]),
            hooks: Hooks::default(),
            skills: Arc::default(),
            memory: None,
            approvals: Approvals::Ask,
            // Each scripted reply claims to have used a million.
            context_tokens: Some(100_000_000),
            models: BTreeMap::new(),
            max_requests: None,
            auto: AutoSettings::default(),
            suggestions: false,
            finish_check: false,
            advisor: None,
            cost_limits: CostLimits::default(),
            agents: None,
            copy: None,
            project: None,
            parent: None,
        }
    }

    fn start(&self) -> Client {
        Client::new(Thread::start(self.config()).unwrap())
    }

    pub fn requests(&self) -> Vec<Vec<Message>> {
        self.script.requests.lock().unwrap().clone()
    }
}

pub struct Client {
    pub thread: Thread,
    pub events: UnboundedReceiver<EventEnvelope>,
}

impl Client {
    pub fn new(thread: Thread) -> Self {
        let (_, events) = thread.subscribe(0);
        Client { thread, events }
    }

    pub fn say(&self, text: &str) {
        self.thread.send(Command::SendMessage {
            text: text.into(),
            images: vec![],
            files: vec![],
        });
    }

    /// Collects events up to the first one that `last` accepts.
    pub async fn until(&mut self, last: impl Fn(&Event) -> bool) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            let next = timeout(Duration::from_secs(20), self.events.recv());
            let event = next.await.expect("no event came").unwrap().event;
            seen.push(event);
            if last(seen.last().unwrap()) {
                return seen;
            }
        }
    }

    pub async fn turn(&mut self) -> (TurnStatus, Vec<Event>) {
        let events = self
            .until(|e| matches!(e, Event::TurnCompleted { .. }))
            .await;
        match events.last().unwrap() {
            Event::TurnCompleted { status, .. } => (status.clone(), events),
            _ => unreachable!(),
        }
    }

    pub async fn approval(&mut self) -> pony_protocol::Approval {
        let asked = |e: &Event| matches!(e, Event::ApprovalRequested { .. });
        match self.until(asked).await.pop().unwrap() {
            Event::ApprovalRequested { approval } => approval,
            _ => unreachable!(),
        }
    }

    pub fn decide(&self, approval_id: &str, decision: Decision) {
        self.thread.send(Command::ResolveApproval {
            approval_id: approval_id.into(),
            decision,
        });
    }
}

fn statuses(events: &[Event]) -> Vec<ToolStatus> {
    let status = |event: &Event| match event {
        Event::ItemCompleted {
            item:
                Item {
                    kind: ItemKind::ToolCall { status, .. },
                    ..
                },
        } => Some(*status),
        _ => None,
    };
    events.iter().filter_map(status).collect()
}

pub fn results(message: &Message) -> Vec<(&str, &str, bool)> {
    let result = |block| match block {
        &Block::ToolResult {
            ref tool_use_id,
            ref text,
            is_error,
            ..
        } => Some((tool_use_id.as_str(), text.as_str(), is_error)),
        _ => None,
    };
    message.content.iter().filter_map(result).collect()
}

pub fn read(path: &str) -> (&'static str, Value) {
    ("read_file", json!({"path": path}))
}

pub fn write(path: &str) -> (&'static str, Value) {
    ("write_file", json!({"path": path, "content": "new\n"}))
}

#[tokio::test]
async fn calls_run_and_their_results_go_back_in_order() {
    let f = Fixture::new(vec![
        Step::Call(vec![read("a.txt"), read("b.txt"), ("nothing", json!({}))]),
        Step::Say("Done."),
    ]);
    let mut client = f.start();
    client.say("look");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    use ToolStatus::{Failed, Succeeded};
    assert_eq!(statuses(&events), [Succeeded, Succeeded, Failed]);
    let requests = f.requests();
    // The facts about the project come before the first message.
    assert!(requests[0][0].text().contains("<environment>"));
    // So does all of a project that is as small as this one.
    assert!(
        requests[0][0]
            .text()
            .contains("<file path=\"b.txt\">\n1\ttwo\n</file>")
    );
    // A small model would take it for one more of them if nothing stood in between.
    let request = format!("{}\n\nlook", prompt::MESSAGE_FOLLOWS);
    assert!(requests[0][0].text().ends_with(&request));
    // The conversation only ever grows.
    assert_eq!(requests[1][..1], requests[0][..]);
    let results = results(&requests[1][2]);
    assert_eq!(results[0], ("call-1-0", "1\tone\n", false));
    assert_eq!(results[1], ("call-1-1", "1\ttwo\n", false));
    assert!(results[2].2);
    let totals = client.thread.totals();
    assert_eq!(totals.usage.input, 2_000_000);
    assert_eq!(totals.known_cost(), Some(8.0));
}

#[tokio::test]
async fn a_change_waits_for_approval() {
    let f = Fixture::new(vec![
        Step::Call(vec![write("c.txt")]),
        Step::Call(vec![write("d.txt")]),
        Step::Call(vec![write("e.txt")]),
        Step::Say("Done."),
    ]);
    let mut client = f.start();
    client.say("write");
    let approval = client.approval().await;
    assert!(approval.detail.contains("+new"));
    assert!(!f.root.join("c.txt").exists());
    let reason = Some("not there".into());
    client.decide(&approval.id, Decision::Deny { reason });
    let approval = client.approval().await;
    client.decide(&approval.id, Decision::AllowForSession);
    // The third call is covered by the answer to the second.
    let (_, events) = client.turn().await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::ApprovalRequested { .. }))
    );
    assert!(!f.root.join("c.txt").exists());
    assert!(f.root.join("d.txt").exists() && f.root.join("e.txt").exists());
    assert!(results(&f.requests()[1][2])[0].1.contains("not there"));
}

#[tokio::test]
async fn without_a_user_everything_that_asks_is_declined() {
    let f = Fixture::new(vec![Step::Call(vec![write("c.txt")]), Step::Say("No.")]);
    let mut config = f.config();
    config.approvals = Approvals::Decline;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("write");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert_eq!(statuses(&events), [ToolStatus::Denied]);
    assert!(!f.root.join("c.txt").exists());
}

#[tokio::test]
async fn a_model_that_only_asks_for_declined_calls_is_stopped() {
    let steps = (0..9).map(|_| Step::Call(vec![write("c.txt")]));
    let f = Fixture::new(steps.collect());
    let mut config = f.config();
    config.approvals = Approvals::Decline;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("write");
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { message } if message.contains("--allow")));
    assert_eq!(f.requests().len(), 3);

    // Allowed calls in between do not let it go on for ever.
    let steps = (0..30).map(|_| Step::Call(vec![read("a.txt"), write("c.txt")]));
    let f = Fixture::new(steps.collect());
    let mut config = f.config();
    config.approvals = Approvals::Decline;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("write");
    assert!(matches!(client.turn().await.0, TurnStatus::Failed { .. }));
    assert_eq!(f.requests().len(), 12);
}

#[tokio::test]
async fn messages_sent_during_a_turn_steer_it() {
    let f = Fixture::new(vec![
        Step::Call(vec![write("c.txt")]),
        Step::Say("Changed course."),
    ]);
    let mut client = f.start();
    client.say("write");
    let approval = client.approval().await;
    client.say("use tabs");
    client.decide(&approval.id, Decision::Allow);
    client.turn().await;
    let requests = f.requests();
    assert_eq!(requests.len(), 2);
    let last = requests[1].last().unwrap();
    assert_eq!(results(last).len(), 1);
    assert_eq!(last.text(), "use tabs");
}

#[tokio::test]
async fn interrupting_a_reply_keeps_the_session_usable() {
    let f = Fixture::new(vec![Step::Hang("Let me thi"), Step::Say("Hello.")]);
    let mut client = f.start();
    client.say("first");
    client.until(|e| matches!(e, Event::ItemDelta { .. })).await;
    client.thread.send(Command::Interrupt);
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Interrupted);
    client.say("second");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert_eq!(f.requests()[1].len(), 2);
}

#[tokio::test]
async fn interrupting_gives_every_call_a_result() {
    let f = Fixture::new(vec![
        Step::Call(vec![
            read("a.txt"),
            ("shell", json!({"command": "sleep 30"})),
            write("c.txt"),
        ]),
        Step::Say("Stopped."),
    ]);
    let mut client = f.start();
    client.say("go");
    let approval = client.approval().await;
    client.decide(&approval.id, Decision::Allow);
    let running = |e: &Event| matches!(e, Event::ItemStarted { .. });
    client.until(running).await;
    client.thread.send(Command::Interrupt);
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Interrupted);
    use ToolStatus::Cancelled;
    assert_eq!(statuses(&events), [Cancelled, Cancelled]);
    client.say("and now?");
    client.turn().await;
    assert_eq!(results(&f.requests()[1][2]).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_breaks_off_is_requested_again() {
    let f = Fixture::new(vec![
        Step::Fail(true),
        Step::Say("Whole."),
        Step::Fail(false),
    ]);
    // Git takes real time, which this test does not have.
    let mut config = f.config();
    config.checkpoints = None;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    assert_eq!(requests[0], requests[1]);
    client.say("again");
    assert!(matches!(client.turn().await.0, TurnStatus::Failed { .. }));
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_only_repeats_itself_is_stopped() {
    let same = "Let me check that again. ".repeat(200);
    let f = Fixture::new(vec![Step::Hang(same.leak()), Step::Say("Whole.")]);
    // Git takes real time, which this test does not have.
    let mut config = f.config();
    config.checkpoints = None;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let told = |event: &Event| matches!(event, Event::Notice { message, .. } if message.contains("over and over"));
    assert!(events.iter().any(told));
}

#[tokio::test]
async fn an_edit_that_keeps_failing_does_not_go_on_for_ever() {
    let edit = || {
        let input = json!({"path": "a.txt", "old_text": "missing", "new_text": "x"});
        Step::Call(vec![("edit_file", input)])
    };
    let mut steps = vec![Step::Call(vec![read("a.txt")])];
    steps.extend((0..20).map(|_| edit()));
    let f = Fixture::new(steps);
    let mut client = f.start();
    client.say("Change it.");
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { .. }));
    // It gets one more chance, with a summary in between.
    assert_eq!(f.requests().len(), 8 + 1 + 7);
}

#[tokio::test]
async fn calls_only_run_when_the_reply_is_complete() {
    let call = || Block::ToolUse {
        id: "x".into(),
        name: "read_file".into(),
        input: json!({"path": "a.txt"}),
    };
    let f = Fixture::new(vec![
        Step::Stop(Stop::MaxTokens, vec![call()]),
        Step::Stop(Stop::Refusal(Some("Unsafe.".into())), vec![call()]),
        Step::Say("Fine."),
    ]);
    let mut client = f.start();
    client.say("go");
    let (status, events) = client.turn().await;
    let TurnStatus::Failed { message } = status else {
        panic!("{status:?}");
    };
    assert!(message.contains("Unsafe."));
    assert!(statuses(&events).is_empty());
    assert!(results(&f.requests()[1][2])[0].1.contains("cut off"));
    client.say("something else");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    // The declined reply is not part of the conversation.
    let last = f.requests().pop().unwrap();
    let assistants = last.iter().filter(|m| m.role == Role::Assistant);
    assert_eq!(assistants.count(), 1);
}

#[tokio::test]
async fn limits_stop_a_turn() {
    let steps = || vec![Step::Call(vec![read("a.txt")]), Step::Say("Done.")];
    let f = Fixture::new(steps());
    let mut config = f.config();
    config.max_requests = Some(1);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    assert!(matches!(client.turn().await.0, TurnStatus::Failed { .. }));

    let f = Fixture::new(steps());
    let mut config = f.config();
    config.cost_limits.session = Some(1.0);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let approval = client.approval().await;
    assert!(approval.title.contains("$4.00"), "{}", approval.title);
    client.decide(&approval.id, Decision::Deny { reason: None });
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { message } if message.contains("$4.00")));

    // All sessions of the day count for the other limit.
    f.script.steps.lock().unwrap().push_back(Step::Say("Done."));
    let mut config = f.config();
    config.cost_limits.day = Some(3.0);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let approval = client.approval().await;
    client.decide(&approval.id, Decision::Allow);
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    client.say("more");
    assert!(client.approval().await.title.contains("$8.00"));
}

#[tokio::test]
async fn a_session_is_resumed_as_it_was() {
    let f = Fixture::new(vec![
        Step::Call(vec![read("a.txt")]),
        Step::Say("One."),
        Step::Say("Two."),
    ]);
    let mut client = f.start();
    client.say("first");
    client.turn().await;
    client.thread.send(Command::Configure {
        model: Some("claude-sonnet-5-6".into()),
        effort: None,
    });
    let id = client.thread.id().to_owned();
    let totals = client.thread.totals();
    let (known, _) = client.thread.subscribe(0);
    client.thread.close().await;

    let thread = Thread::resume(f.config(), &id).unwrap();
    // A client can have seen more events than there are in the file.
    let seen = known.last().unwrap().seq + 1000;
    assert!(!thread.subscribe(seen).0.is_empty());
    assert_eq!(thread.model().0, "claude-sonnet-5-6");
    assert_eq!(thread.totals(), totals);
    let (history, _) = thread.subscribe(0);
    let seqs: Vec<_> = history.iter().map(|e| e.seq).collect();
    assert!(seqs.windows(2).all(|pair| pair[0] < pair[1]));
    let mut client = Client::new(thread);
    client.say("second");
    client.turn().await;
    let requests = f.requests();
    assert_eq!(requests[2][..3], requests[1][..]);
    assert_eq!(requests[2].len(), 5);
}

#[tokio::test]
async fn a_client_can_catch_up() {
    let f = Fixture::new(vec![Step::Say("Hello.")]);
    let mut client = f.start();
    client.say("hi");
    client.turn().await;
    let (all, _) = client.thread.subscribe(0);
    let (missed, _) = client.thread.subscribe(all[1].seq);
    assert_eq!(missed.len(), all.len() - 2);
    assert!(Path::new(&f.dir.path().join("home/sessions")).is_dir());
}

fn restored(events: Vec<Event>) -> (Vec<String>, bool) {
    match events.into_iter().next_back() {
        Some(Event::FilesRestored {
            files,
            conversation,
            ..
        }) => (files, conversation),
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn a_turn_can_be_undone_and_redone() {
    let f = Fixture::new(vec![
        Step::Say("Hello."),
        Step::Call(vec![write("c.txt")]),
        Step::Say("Written."),
        Step::Say("Again."),
        Step::Say("Sure."),
    ]);
    let config = f.config();
    config.gate.set_mode(Mode::AcceptEdits);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("first");
    client.turn().await;
    client.say("second");
    client.turn().await;
    assert!(f.root.join("c.txt").exists());

    let done = |e: &Event| matches!(e, Event::FilesRestored { .. });
    client.thread.send(Command::Undo { conversation: true });
    let undone = restored(client.until(done).await);
    assert_eq!(undone, (vec!["c.txt".to_owned()], true));
    assert!(!f.root.join("c.txt").exists());
    client.thread.send(Command::Redo);
    client.until(done).await;
    assert!(f.root.join("c.txt").exists());

    // The model no longer knows the turn, also after a restart.
    let id = client.thread.id().to_owned();
    client.thread.close().await;
    let mut client = Client::new(Thread::resume(f.config(), &id).unwrap());
    client.say("third");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert_eq!(last.len(), 3);
    assert!(!format!("{last:?}").contains("second"));

    // Taking everything back brings the opening back too.
    client.thread.send(Command::Undo { conversation: true });
    client.until(done).await;
    client.thread.send(Command::Undo { conversation: true });
    client.until(done).await;
    client.say("fresh");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert_eq!(last.len(), 1);
    assert!(
        last[0].text().starts_with("<environment>") || last[0].text().contains("<environment>")
    );
}

#[tokio::test]
async fn an_approved_plan_ends_plan_mode() {
    let plan = || ("present_plan", json!({"plan": "Write c.txt"}));
    let f = Fixture::new(vec![
        Step::Call(vec![write("c.txt")]),
        Step::Call(vec![plan()]),
        Step::Call(vec![write("c.txt")]),
        Step::Say("Done."),
    ]);
    let mut client = f.start();
    client.thread.send(Command::SetMode { mode: Mode::Plan });
    client.say("write");
    let approval = client.approval().await;
    assert_eq!(approval.detail, "Write c.txt");
    assert!(!f.root.join("c.txt").exists());
    client.decide(&approval.id, Decision::AllowForSession);
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    use ToolStatus::Succeeded;
    assert_eq!(statuses(&events), [Succeeded, Succeeded]);
    assert_eq!(client.thread.mode(), Mode::AcceptEdits);
    assert!(f.root.join("c.txt").exists());
    let requests = f.requests();
    assert!(requests[0][0].text().contains("\"plan\""));
    // The approval itself told the model, so there is no second note.
    assert!(!requests[2].last().unwrap().text().contains("<note>"));
}

#[tokio::test]
async fn a_full_conversation_is_summarized() {
    let f = Fixture::new(vec![
        Step::Say("One."),
        Step::Call(vec![read("a.txt")]),
        Step::Say("They read a file."),
        Step::Say("Two."),
        Step::Say("Three."),
        Step::Say("Four."),
    ]);
    let mut config = f.config();
    config.context_tokens = Some(1_100_000);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("first");
    client.turn().await;
    client.say("read it");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let compacted = |e: &&Event| matches!(e, Event::Compacted { .. });
    assert_eq!(events.iter().filter(compacted).count(), 1);
    let requests = f.requests();
    let asked = requests[2].last().unwrap().text();
    assert!(asked.contains("replaced by a summary"), "{asked}");
    let folder = format!("The project folder is {}.", f.root.display());
    assert!(asked.contains(&folder), "{asked}");
    // The model goes on with only the summary, and still knows what was asked.
    assert_eq!(requests[3].len(), 1);
    let text = requests[3][0].text();
    assert!(text.contains("They read a file.") && text.contains("read it"));
    // It also keeps its last steps, with what they gave.
    let steps = text.split_once("<recent>").unwrap().1;
    assert!(
        steps.contains("You called read_file") && steps.contains("1\tone"),
        "{steps}"
    );
    assert!(text.contains("<environment>"));

    let id = client.thread.id().to_owned();
    client.thread.close().await;
    let mut client = Client::new(Thread::resume(f.config(), &id).unwrap());
    client.say("and now?");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert_eq!(last.len(), 3);
    assert_eq!(last[0], requests[3][0]);

    // The conversation can also go back to before the summary.
    std::fs::write(f.root.join("a.txt"), "changed").unwrap();
    let done = |e: &Event| matches!(e, Event::FilesRestored { .. });
    client.thread.send(Command::Undo { conversation: true });
    let undone = restored(client.until(done).await);
    assert_eq!(undone, (vec!["a.txt".to_owned()], true));
    client.thread.send(Command::Undo { conversation: true });
    client.until(done).await;
    client.say("again");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert_eq!(last.len(), 3);
    assert_eq!(last[..2], requests[1][..2]);
}

#[tokio::test]
async fn a_session_goes_back_to_any_message() {
    let files = ["one.txt", "two.txt", "three.txt"];
    let mut steps = Vec::new();
    for file in files {
        steps.extend([Step::Call(vec![write(file)]), Step::Say("Written.")]);
    }
    steps.extend([Step::Say("Yes."), Step::Say("Yes."), Step::Say("Yes.")]);
    let f = Fixture::new(steps);
    let there = || files.map(|file| f.root.join(file).exists());
    let config = f.config();
    config.gate.set_mode(Mode::AcceptEdits);
    let mut client = Client::new(Thread::start(config).unwrap());
    let mut turns = Vec::new();
    for file in files {
        client.say(file);
        let (_, events) = client.turn().await;
        turns.extend(events.into_iter().find_map(|event| match event {
            Event::TurnStarted { turn_id } => Some(turn_id),
            _ => None,
        }));
    }
    let done = |e: &Event| matches!(e, Event::FilesRestored { .. });
    let go = |turn: usize, files, conversation| Command::GoBack {
        turn_id: turns[turn].clone(),
        files,
        conversation,
    };

    // Only the files, back and forth. The model hears of it.
    client.thread.send(go(0, true, false));
    client.until(done).await;
    assert_eq!(there(), [false, false, false]);
    client.thread.send(go(2, true, false));
    client.until(done).await;
    assert_eq!(there(), [true, true, false]);
    client.thread.send(Command::Redo);
    client.until(done).await;
    assert_eq!(there(), [false, false, false]);
    client.thread.send(go(1, true, false));
    client.until(done).await;
    assert_eq!(there(), [true, false, false]);
    client.say("files");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert_eq!(last.len(), 13);
    let told = last.last().unwrap().text();
    assert!(told.contains("before the last 2 turns"), "{told}");

    // Only the conversation, also after a restart.
    let id = client.thread.id().to_owned();
    client.thread.close().await;
    let mut client = Client::new(Thread::resume(f.config(), &id).unwrap());
    client.thread.send(go(1, false, true));
    let back = restored(client.until(done).await);
    assert_eq!(back, (vec![], true));
    assert_eq!(there(), [true, false, false]);
    client.say("chat");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert_eq!(last.len(), 5);
    assert!(!format!("{last:?}").contains("two.txt"));
    assert!(last[4].text().contains("files stayed as they are"));

    // Both. A message that is gone cannot be gone back to.
    client.thread.send(go(2, true, true));
    let refused =
        |e: &Event| matches!(e, Event::Notice { message, .. } if message.contains("no longer"));
    client.until(refused).await;
    client.thread.send(go(0, true, true));
    let back = restored(client.until(done).await);
    assert_eq!(back, (vec!["one.txt".to_owned()], true));
    client.say("fresh");
    client.turn().await;
    assert_eq!(f.requests().pop().unwrap().len(), 1);
}

#[tokio::test]
async fn a_conversation_that_is_already_too_long_is_rescued() {
    let f = Fixture::new(vec![
        Step::Call(vec![read("long.txt")]),
        Step::Stop(Stop::ContextFull, vec![]),
        Step::Say("A long file."),
        Step::Say("Done."),
    ]);
    std::fs::write(f.root.join("long.txt"), "some line\n".repeat(1500)).unwrap();
    let mut client = f.start();
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    assert!(results(&requests[1][2])[0].1.len() > 10_000);
    assert_eq!(requests[2].len(), 1);
    let transcript = requests[2][0].text();
    assert!(transcript.contains("Person: go") && transcript.contains("You called read_file"));
    assert!(transcript.contains("some line") && transcript.len() < 4_000);
    assert_eq!(requests[3].len(), 1);
}

/// Reads two files, and is full before the second one.
fn full_conversation(replies: Vec<Step>) -> (Fixture, Client) {
    let mut steps = vec![Step::Say("One."), Step::Call(vec![read("a.txt")])];
    steps.extend(replies);
    let f = Fixture::new(steps);
    let mut config = f.config();
    config.context_tokens = Some(1_100_000);
    let client = Client::new(Thread::start(config).unwrap());
    (f, client)
}

fn thinks_only() -> Step {
    let text = "Hmm, let me see.".into();
    Step::Stop(Stop::MaxTokens, vec![Block::Reasoning { text }])
}

#[tokio::test]
async fn a_model_that_writes_no_summary_gets_a_transcript() {
    for failure in [thinks_only(), Step::Call(vec![read("b.txt")])] {
        let (f, mut client) =
            full_conversation(vec![failure, Step::Say("They read a."), Step::Say("Done.")]);
        client.say("first");
        client.turn().await;
        client.say("review it");
        assert_eq!(client.turn().await.0, TurnStatus::Completed);
        let requests = f.requests();
        assert!(requests[3][0].text().contains("Person: review it"));
        assert!(requests[4][0].text().contains("They read a."));
    }
}

#[tokio::test]
async fn work_goes_on_without_any_summary() {
    let (f, mut client) = full_conversation(vec![
        thinks_only(),
        Step::Stop(Stop::ContextFull, vec![]),
        thinks_only(),
        Step::Call(vec![read("b.txt")]),
        // One rescue does not rule out the next one.
        Step::Stop(Stop::ContextFull, vec![]),
        Step::Say("They read b."),
        Step::Say("Done."),
    ]);
    client.say("first");
    client.turn().await;
    client.say("review it");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let compacted = |e: &&Event| matches!(e, Event::Compacted { .. });
    assert_eq!(events.iter().filter(compacted).count(), 2);
    let kept = f.requests()[5][0].text();
    assert!(
        kept.contains("Person: first") && kept.contains("You: One."),
        "{kept}"
    );
    assert!(kept.contains("a.txt") && kept.contains("<environment>"));
}

#[tokio::test]
async fn the_model_decides_when_a_conversation_is_full() {
    let f = Fixture::new(vec![
        Step::Say("One."),
        Step::Say("Two."),
        Step::Say("Three."),
        Step::Say("They counted."),
        Step::Say("Four."),
    ]);
    // Each reply claims to have used a million tokens, and the setting would leave plenty of room.
    let mut client = f.start();
    let models = [None, Some("size-2000000"), None, Some("size-1100000")];
    for (turn, model) in models.into_iter().enumerate() {
        if let Some(model) = model {
            client.thread.send(Command::Configure {
                model: Some(model.into()),
                effort: None,
            });
        }
        client.say("count");
        let (status, events) = client.turn().await;
        assert_eq!(status, TurnStatus::Completed);
        let compacted = |e: &Event| matches!(e, Event::Compacted { .. });
        assert_eq!(events.iter().any(compacted), turn == 3, "turn {turn}");
    }
    assert_eq!(client.thread.context_limit(), Some(1_100_000));
}

fn hook(event: HookEvent, tools: &[&str], posix: &str, powershell: &str) -> Hook {
    Hook {
        event,
        tools: tools.iter().map(|tool| tool.to_string()).collect(),
        command: if cfg!(windows) { powershell } else { posix }.into(),
        timeout_seconds: None,
    }
}

fn objects(event: HookEvent, tools: &[&str]) -> Hook {
    let powershell = "[Console]::Error.WriteLine('not today'); exit 2";
    hook(event, tools, "echo 'not today' >&2; exit 2", powershell)
}

fn with_hooks(f: &Fixture, hooks: Vec<Hook>) -> Client {
    let mut config = f.config();
    config.gate.set_mode(Mode::AcceptEdits);
    config.hooks = Hooks(hooks.into());
    Client::new(Thread::start(config).unwrap())
}

#[tokio::test]
async fn hooks_can_prevent_calls_and_comment_on_them() {
    let f = Fixture::new(vec![
        Step::Call(vec![write("c.txt"), read("a.txt")]),
        Step::Say("Done."),
    ]);
    let keep_input = hook(
        HookEvent::AfterTool,
        &[],
        "cat > input.json",
        "[Console]::In.ReadToEnd() | Set-Content -Encoding utf8 input.json",
    );
    let mut client = with_hooks(
        &f,
        vec![
            objects(HookEvent::BeforeTool, &["write_*"]),
            keep_input,
            objects(HookEvent::AfterTool, &["read_file"]),
            hook(
                HookEvent::SessionStart,
                &[],
                "echo on call: Kim",
                "echo 'on call: Kim'",
            ),
            hook(HookEvent::TurnEnd, &[], "exit 7", "exit 7"),
        ],
    );
    client.say("go");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert!(!f.root.join("c.txt").exists());
    let requests = f.requests();
    assert!(requests[0][0].text().contains("on call: Kim"));
    let results = results(&requests[1][2]);
    assert!(results[0].1.contains("prevents this call: not today"));
    assert!(results[1].1.contains("one") && results[1].1.contains("says: not today"));
    let input = std::fs::read_to_string(f.root.join("input.json")).unwrap();
    let input: Value = serde_json::from_str(input.trim_start_matches('\u{feff}')).unwrap();
    assert_eq!(input["event"], "after_tool");
    assert_eq!(
        (&input["tool"], &input["mode"]),
        (&json!("read_file"), &json!("accept-edits"))
    );
    assert_eq!(input["input"]["path"], "a.txt");
    let failed =
        |e: &Event| matches!(e, Event::Notice { message, .. } if message.contains("exit code 7"));
    assert!(events.iter().any(failed));
}

#[tokio::test]
async fn hooks_can_hold_back_a_message_and_keep_the_model_going() {
    let f = Fixture::new(vec![Step::Say("never")]);
    let mut client = with_hooks(&f, vec![objects(HookEvent::BeforePrompt, &[])]);
    client.say("a secret");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert!(f.requests().is_empty());

    // The model is not kept going for ever.
    let f = Fixture::new((0..9).map(|_| Step::Say("Done.")).collect());
    let mut client = with_hooks(&f, vec![objects(HookEvent::TurnEnd, &[])]);
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    assert_eq!(requests.len(), 4);
    assert!(requests[3].last().unwrap().text().contains("not today"));
}

#[tokio::test]
async fn skills_are_loaded_when_they_are_needed() {
    let call = ("use_skill", json!({"name": "tidy", "arguments": "all"}));
    let f = Fixture::new(vec![
        Step::Call(vec![call, ("use_skill", json!({"name": "other"}))]),
        Step::Say("Done."),
    ]);
    let folder = f.root.join(".agents/skills/tidy");
    std::fs::create_dir_all(&folder).unwrap();
    let text = "---\nname: tidy\ndescription: Cleans up\n---\nClean $ARGUMENTS now.";
    std::fs::write(folder.join("SKILL.md"), text).unwrap();
    std::fs::write(folder.join("list.md"), "x").unwrap();
    let mut config = f.config();
    config.skills = Arc::new(Skills::load(&config.home, None, &f.root));
    config.tools.push(Arc::new(UseSkill(config.skills.clone())));
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("tidy up");
    client.turn().await;
    let requests = f.requests();
    assert!(requests[0][0].text().contains("- tidy: Cleans up"));
    let results = results(&requests[1][2]);
    assert!(results[0].1.contains("Its other files: list.md"));
    assert!(results[0].1.ends_with("Clean all now."));
    assert!(results[1].1.contains("no skill named other"));
}

#[tokio::test]
async fn notes_reach_the_next_session() {
    let f = Fixture::new(vec![
        Step::Call(vec![("remember", json!({"note": "Use tabs"}))]),
        Step::Say("Noted."),
        Step::Say("Tabs it is."),
    ]);
    let config = || {
        let mut config = f.config();
        let memory = Arc::new(Memory::new(&config.home, &f.root));
        config.tools.push(Arc::new(crate::Remember(memory.clone())));
        config.memory = Some(memory);
        config
    };
    let mut client = Client::new(Thread::start(config()).unwrap());
    client.say("always use tabs");
    let approval = client.approval().await;
    assert_eq!(approval.detail, "Remember: Use tabs");
    client.decide(&approval.id, Decision::Allow);
    client.turn().await;
    let mut client = Client::new(Thread::start(config()).unwrap());
    client.say("go");
    client.turn().await;
    let last = f.requests().pop().unwrap();
    assert!(last[0].text().contains("- Use tabs\n</memory>"));
}

/// The text blocks and results of a message.
pub fn texts(message: &Message) -> Vec<&str> {
    let texts = message.content.iter().filter_map(|block| match block {
        Block::Text { text } | Block::ToolResult { text, .. } => Some(text.as_str()),
        _ => None,
    });
    texts.collect()
}

#[tokio::test]
async fn a_model_that_stops_too_early_goes_on() {
    let thinking = || Block::Reasoning { text: "Hm.".into() };
    let f = Fixture::new(vec![
        Step::Say("Now let me read a.txt:"),
        Step::Call(vec![("read_file", json!({"path": "a.txt"}))]),
        Step::Stop(Stop::EndTurn, vec![thinking()]),
        Step::Stop(Stop::MaxTokens, vec![thinking()]),
        Step::Stop(Stop::EndTurn, vec![thinking()]),
        Step::Say("It says one."),
    ]);
    let mut client = f.start();
    client.say("What does a.txt say?");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    // It is asked only twice in a row, and then the user hears of it.
    let requests = f.requests();
    assert_eq!(requests.len(), 5);
    let last = |index: usize| texts(requests[index].last().unwrap()).concat();
    assert!(last(1).contains("did not do it"));
    assert!(last(3).contains("no answer and no call"));
    assert!(last(4).contains("took up all the room"));
    let told = events.iter().any(|event| {
        matches!(event, Event::Notice { message, .. } if message.contains("without an answer"))
    });
    assert!(told);
}

#[tokio::test]
async fn a_model_that_goes_in_circles_is_told_and_then_stopped() {
    let read = || Step::Call(vec![("read_file", json!({"path": "long.txt"}))]);
    let f = Fixture::new((0..20).map(|_| read()).collect());
    let long = "a line of text\n".repeat(50);
    std::fs::write(f.root.join("long.txt"), &long).unwrap();
    let mut client = f.start();
    client.say("Read it.");
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { .. }));
    let requests = f.requests();
    // It gets one more chance, with a summary in between.
    assert_eq!(requests.len(), 7 + 1 + 7);
    let last = |index: usize| texts(requests[index].last().unwrap()).concat();
    assert!(last(1).contains("a line of text"));
    assert!(last(2).contains("exactly the same") && !last(2).contains("a line of text"));
    assert!(!last(2).contains("<note>"));
    assert!(last(3).contains("You are repeating calls"));
}

#[tokio::test]
async fn a_small_model_gets_long_files_in_parts() {
    let read = |offset| ("read_file", json!({"path": "long.txt", "offset": offset}));
    let f = Fixture::new(vec![
        Step::Call(vec![read(1)]),
        Step::Call(vec![read(1), read(2), read(3), read(4)]),
        // By now the scripted replies used more than there is, so there is a summary.
        Step::Say("They read it."),
        Step::Say("Done."),
    ]);
    let long: String = (1..=5000).map(|n| format!("line {n}\n")).collect();
    std::fs::write(f.root.join("long.txt"), long).unwrap();
    let config = ThreadConfig {
        model: "size-50000".into(),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Read it.");
    let (_, events) = client.turn().await;
    let results = events.iter().filter_map(|event| match event {
        Event::ItemCompleted { item } => match &item.kind {
            ItemKind::ToolCall { output, .. } => Some(output),
            _ => None,
        },
        _ => None,
    });
    let results: Vec<_> = results.collect();
    let first = results[0];
    assert!(first.len() < 50_000 / 8 * 3 + 300, "{}", first.len());
    assert!(!first.contains("bytes left out"));
    assert!(first.contains("of 5000. For more, continue with offset"));
    let all: usize = results[1..5].iter().map(|text| text.len()).sum();
    assert!(all < 52_000, "{all}");
}

#[tokio::test]
async fn open_tasks_survive_a_summary() {
    let tasks = json!({"tasks": [
        {"title": "Read a", "status": "done"},
        {"title": "Read b", "status": "in_progress"},
    ]});
    let (f, mut client) = full_conversation(vec![
        Step::Say("They read a."),
        Step::Call(vec![("update_tasks", tasks), read("b.txt")]),
        // The model is asked about the open task, and by then there is a new summary.
        Step::Say("Halfway."),
        Step::Say("They began with b."),
        Step::Say("That was all."),
    ]);
    client.say("first");
    client.turn().await;
    client.say("review it");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let last = f.requests().pop().unwrap()[0].text();
    assert!(last.contains("They began with b."), "{last}");
    assert!(last.contains("- [in_progress] Read b"), "{last}");
    assert!(last.contains("at least in part: a.txt, b.txt"), "{last}");
}

#[tokio::test]
async fn a_call_that_cannot_be_prepared_still_has_a_title() {
    let f = Fixture::new(vec![
        Step::Call(vec![("no_such_tool", json!({}))]),
        Step::Say("Done."),
    ]);
    let mut client = f.start();
    client.say("Go.");
    let (_, events) = client.turn().await;
    let title = events.iter().find_map(|event| match event {
        Event::ItemCompleted { item } => match &item.kind {
            ItemKind::ToolCall { title, .. } => Some(title.as_str()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(title, Some("No such tool"));
}

#[tokio::test]
async fn a_review_ends_with_its_list() {
    let finding = json!({"title": "Off by one", "detail": "x", "severity": "high"});
    let f = Fixture::new(vec![
        Step::Say("a.txt is off by one."),
        Step::Call(vec![("report_findings", json!({"findings": [finding]}))]),
        Step::Say("One finding."),
    ]);
    let mut client = f.start();
    client.say("Review a.txt, and use report_findings.");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let asked = texts(f.requests()[1].last().unwrap()).concat();
    assert!(asked.contains("have not called report_findings"), "{asked}");
    let title = events.iter().find_map(|event| match event {
        Event::ItemCompleted { item } => match &item.kind {
            ItemKind::ToolCall { title, .. } => Some(title.as_str()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(title, Some("Review: 1 finding"));

    client.thread.send(Command::MarkFinding {
        item_id: "i".into(),
        index: 0,
        mark: pony_protocol::FindingMark::Sent,
    });
    let (events, _) = client.thread.subscribe(0);
    let last = &events.last().unwrap().event;
    assert!(matches!(last, Event::FindingMarked { index: 0, .. }));
    assert!(last.is_durable());
}

#[tokio::test]
async fn a_question_gets_an_answer() {
    let question = || {
        let choices = json!([{"label": "Red", "explanation": "It is warm"}, {"label": "Blue"}]);
        let input = json!({"question": "Which colour?", "choices": choices});
        Step::Call(vec![("ask_user", input)])
    };
    let f = Fixture::new(vec![question(), question(), Step::Say("Done.")]);
    let mut client = f.start();
    client.say("Paint it.");
    let approval = client.approval().await;
    assert_eq!(approval.choices, ["Red", "Blue"]);
    assert_eq!(
        approval.detail,
        "Which colour?\n1. Red: It is warm\n2. Blue"
    );
    let text = "Blue".into();
    client.decide(&approval.id, Decision::Answer { text });
    let approval = client.approval().await;
    client.decide(&approval.id, Decision::Allow);
    client.turn().await;
    let last = |index: usize| texts(f.requests()[index].last().unwrap()).concat();
    assert_eq!(last(1), "The person answered: Blue");
    assert!(last(2).contains("leaves this to you"));

    let f = Fixture::new(vec![question(), Step::Say("Done.")]);
    let config = ThreadConfig {
        approvals: Approvals::Decline,
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Paint it.");
    client.turn().await;
    let told = texts(f.requests()[1].last().unwrap()).concat();
    assert!(told.contains("Nobody is there to answer"));
    assert!(told.contains("Paint it."));
}

#[tokio::test]
async fn old_thoughts_go_before_the_conversation_does() {
    for limits_thinking in [true, false] {
        let step = |n: usize| {
            let text = format!("{}So step {n} is next.", "Hm, let me see. ".repeat(400));
            let call = Block::ToolUse {
                id: format!("call-{n}"),
                name: "glob".into(),
                input: json!({"pattern": format!("{n}*")}),
            };
            Step::Stop(Stop::ToolUse, vec![Block::Reasoning { text }, call])
        };
        let mut steps: Vec<_> = (0..8).map(step).collect();
        if !limits_thinking {
            steps.push(Step::Say("A summary."));
        }
        steps.push(Step::Say("Done."));
        let f = Fixture::new(steps);
        let flag = &f.script.limits_thinking;
        flag.store(limits_thinking, std::sync::atomic::Ordering::Relaxed);
        // Each thought has about 1,600 tokens.
        let config = ThreadConfig {
            model: "true-size-14000".into(),
            ..f.config()
        };
        let mut client = Client::new(Thread::start(config).unwrap());
        client.say("Think about it.");
        let (status, events) = client.turn().await;
        assert_eq!(status, TurnStatus::Completed);
        let compacted = events.iter().any(|e| matches!(e, Event::Compacted { .. }));
        // Other servers may sign thoughts, so there they stay as they are.
        assert_eq!(compacted, !limits_thinking);
        if limits_thinking {
            let last = f.requests().pop().unwrap();
            let Block::Reasoning { text } = &last[1].content[0] else {
                panic!("the thought is gone");
            };
            assert!(text.len() < 600 && text.ends_with("So step 0 is next."));
        }
    }
}

#[tokio::test]
async fn old_results_go_before_the_conversation_does() {
    let names: Vec<String> = (0..12).map(|n| format!("{n}.txt")).collect();
    let read = |name: &String| Step::Call(vec![("read_file", json!({"path": name}))]);
    let mut steps: Vec<_> = names.iter().map(read).collect();
    steps.push(read(&names[0]));
    steps.push(Step::Say("Done."));
    let f = Fixture::new(steps);
    for name in &names {
        let text = format!("this is {name}\n").repeat(300);
        std::fs::write(f.root.join(name), text).unwrap();
    }
    // Each file has about 1,500 tokens, so all of them together do not fit.
    let config = ThreadConfig {
        model: "true-size-14000".into(),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Read them all.");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert!(!events.iter().any(|e| matches!(e, Event::Compacted { .. })));
    let last = f.requests().pop().unwrap();
    // What the person said is still there, and so is what came last.
    assert!(last[0].text().contains("Read them all."));
    assert!(texts(&last[2])[0].contains("was dropped"));
    assert!(texts(&last[24])[0].contains("this is 11.txt"));
    // The first file can be read again.
    assert!(texts(&last[26])[0].contains("this is 0.txt"));
}

#[tokio::test]
async fn attached_files_can_be_read_without_asking() {
    use base64::{Engine, prelude::BASE64_STANDARD};
    let f = Fixture::new(vec![Step::Say("Seen."), Step::Say("Again.")]);
    let mut client = f.start();
    let long = "a line\n".repeat(5_000);
    let file = |name: &str, text: &str| FileData {
        name: name.into(),
        data: BASE64_STANDARD.encode(text),
    };
    client.thread.send(Command::SendMessage {
        text: "Look at these".into(),
        images: vec![],
        files: vec![file("short.txt", "hello\n"), file("long.log", &long)],
    });
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let names = events.iter().find_map(|event| match event {
        Event::ItemCompleted { item } => match &item.kind {
            ItemKind::UserMessage { files, .. } => Some(files.clone()),
            _ => None,
        },
        _ => None,
    });
    assert_eq!(names.unwrap(), ["short.txt", "long.log"]);
    let first = f.requests()[0][0].text();
    assert!(
        first.contains("/short.txt\">\nhello\n</attached>"),
        "{first}"
    );
    assert!(first.contains("35000 bytes") && !first.contains("a line"));
    assert!(first.ends_with("Look at these"));

    let start = first.find(".pony/attachments").unwrap();
    let path = &first[start..start + first[start..].find('"').unwrap()];
    assert_eq!(
        f.config()
            .gate
            .check(&pony_tools::Access::Read(f.root.join(path))),
        crate::permissions::Verdict::Allow
    );

    // What the server counted is shared out.
    let found = client.thread.context_use(10_000);
    assert_eq!(found.used, 10_000);
    assert!(found.parts.iter().any(|part| part.name == "Attached files"));

    client.thread.send(Command::SendMessage {
        text: "And this".into(),
        images: vec![],
        files: vec![FileData {
            name: "broken".into(),
            data: "?".into(),
        }],
    });
    let (_, events) = client.turn().await;
    let told = |event: &Event| matches!(event, Event::Notice { message, .. } if message.contains("broken could not be attached"));
    assert!(events.iter().any(told));
    let last = f.requests()[1].last().unwrap().text();
    assert!(last.contains("could not be attached") && last.ends_with("And this"));
}

/// Whether each message with a picture still has it, with the text next to it.
fn with_pictures(messages: &[Message]) -> usize {
    messages.iter().map(|m| pictures::count(&m.content)).sum()
}

fn add_picture(f: &Fixture, name: &str) {
    std::fs::write(f.root.join(name), b"\x89PNG\r\n\x1a\n").unwrap();
}

#[tokio::test]
async fn a_model_that_cannot_see_gets_no_pictures() {
    let f = Fixture::new(vec![
        Step::Call(vec![read("p.png")]),
        Step::Say("A menu."),
        Step::Say("I cannot see it."),
        Step::Say("I see both."),
    ]);
    add_picture(&f, "p.png");
    let sees = |sees| *f.script.sees.lock().unwrap() = Some(sees);
    let mut client = f.start();
    let mut attached = pony_tools::Attached::default();
    attached.add(&f.root.join("p.png")).unwrap();
    let show = |text: &str| Command::SendMessage {
        text: text.into(),
        images: attached.images.clone(),
        files: vec![],
    };
    sees(true);
    client.say("look at p.png");
    client.turn().await;
    // The server was started again without the file for pictures, and later with it.
    sees(false);
    client.thread.send(show("and this?"));
    let (_, events) = client.turn().await;
    let warned = |e: &Event| matches!(e, Event::Notice { message, .. } if message.contains("cannot see pictures"));
    assert!(events.iter().any(warned));
    sees(true);
    client.say("and now?");
    client.turn().await;
    let requests = f.requests();
    let counts: Vec<_> = requests.iter().map(|r| with_pictures(r)).collect();
    assert_eq!(counts, [0, 1, 0, 2]);
    assert!(results(&requests[2][2])[0].1.contains("cannot see it"));
    assert!(requests[2][4].text().contains("There is a picture here"));
}

#[tokio::test]
async fn a_picture_that_the_server_refuses_does_not_end_the_conversation() {
    let f = Fixture::new(vec![
        Step::Call(vec![read("p.png")]),
        Step::Refuse("The server answered 400: Failed to load image or audio file"),
        Step::Say("Then without it."),
        Step::Refuse("The server answered 400: something else"),
    ]);
    add_picture(&f, "p.png");
    let mut client = f.start();
    client.say("look at p.png");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    client.say("go on");
    assert!(matches!(client.turn().await.0, TurnStatus::Failed { .. }));
    let requests = f.requests();
    let counts: Vec<_> = requests.iter().map(|r| with_pictures(r)).collect();
    assert_eq!(counts, [0, 1, 0, 0]);
}

#[tokio::test]
async fn a_file_that_was_read_last_stays_when_old_results_go() {
    let names: Vec<String> = (0..8).map(|n| format!("{n}.txt")).collect();
    let read = |name: &String| ("read_file", json!({"path": name}));
    let mut steps: Vec<_> = names[..5]
        .iter()
        .map(|n| Step::Call(vec![read(n)]))
        .collect();
    steps.extend((0..3).map(|n| Step::Call(vec![("glob", json!({"pattern": format!("{n}*")}))])));
    steps.push(Step::Call(names[5..].iter().map(read).collect()));
    steps.push(Step::Say("Done."));
    let f = Fixture::new(steps);
    for name in &names {
        let text = format!("this is {name}\n").repeat(300);
        std::fs::write(f.root.join(name), text).unwrap();
    }
    let config = ThreadConfig {
        model: "true-size-14000".into(),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Work on them.");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let last = f.requests().pop().unwrap();
    for old in [2, 4, 6] {
        assert!(texts(&last[old])[0].contains("was dropped"), "{old}");
    }
    assert!(texts(&last[10])[0].contains("this is 4.txt"));
}

#[tokio::test]
async fn old_pictures_go_before_the_conversation_does() {
    let names: Vec<String> = (0..12).map(|n| format!("{n}.png")).collect();
    let read = |name: &String| Step::Call(vec![("read_file", json!({"path": name}))]);
    let mut steps: Vec<_> = names.iter().map(read).collect();
    steps.push(Step::Say("Done."));
    let f = Fixture::new(steps);
    for name in &names {
        add_picture(&f, name);
    }
    let config = ThreadConfig {
        model: "true-size-14000".into(),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Look at them all.");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert!(!events.iter().any(|e| matches!(e, Event::Compacted { .. })));
    let requests = f.requests();
    let most = requests.iter().map(|r| with_pictures(r)).max().unwrap();
    assert!((4..9).contains(&most), "{most}");
    let last = requests.last().unwrap();
    // What it was called stays.
    let first = results(&last[2])[0].1;
    assert!(first.contains("0.png") && first.contains("old picture was dropped"));
    assert_eq!(pictures::count(&last[24].content), 1);
}

//! Sub-agents, with a scripted model.

use std::time::Duration;

use pony_protocol::{AgentState, model::Block};
use serde_json::{Value, json};
use tokio::sync::Barrier;

use super::{
    tests::{Client, Fixture, Script, Step, read, results, write},
    *,
};
use crate::{Roles, settings::AgentSettings};
use pony_tools::{Shell, ToolContext};

pub(super) fn fixture(
    main: Vec<Step>,
    roles: Vec<(&'static str, Vec<Step>)>,
    slots: Option<usize>,
) -> Fixture {
    let mut f = Fixture::new(vec![]);
    let roles = roles.into_iter().map(|(text, steps)| (text, steps.into()));
    f.script = Arc::new(Script {
        steps: Mutex::new(main.into()),
        roles: Mutex::new(roles.collect()),
        slots,
        ..Script::default()
    });
    f
}

pub(super) fn with_agents(f: &Fixture) -> ThreadConfig {
    ThreadConfig {
        agents: Some(Arc::new(Agents::new(
            &AgentSettings::default(),
            Roles::default(),
        ))),
        ..f.config()
    }
}

/// `None` if this computer has no sandbox.
pub(super) fn with_sandboxed_agents(f: &Fixture) -> Option<ThreadConfig> {
    let mut config = with_agents(f);
    let sandbox = pony_tools::Sandbox::new(pony_sandbox::Options {
        root: f.root.clone(),
        home: f.config().home,
        ..Default::default()
    });
    let Some(sandbox) = sandbox.ok().filter(|sandbox| sandbox.blocks_network()) else {
        assert!(cfg!(windows) || std::env::var_os("PONY_REQUIRE_SANDBOX").is_none());
        return None;
    };
    config.context = ToolContext::new(f.root.clone(), Shell::detect(), vec![])
        .with_sandbox(Some(Arc::new(sandbox)));
    Some(config)
}

fn start(f: &Fixture) -> Client {
    Client::new(Thread::start(with_agents(f)).unwrap())
}

pub(super) fn agent(name: &str, task: &str, kind: &str) -> (&'static str, Value) {
    ("agent", json!({"name": name, "task": task, "kind": kind}))
}

pub(super) fn main_requests(f: &Fixture) -> Vec<Vec<Message>> {
    let mut requests = f.requests();
    requests.retain(|messages| messages[0].text().ends_with("go"));
    requests
}

#[tokio::test]
async fn a_later_request_can_use_agents_again() {
    let look = |answer| vec![Step::Say(answer)];
    let f = fixture(
        vec![
            Step::Call(vec![agent("one", "TASK-1", "explore")]),
            Step::Say("Done."),
            Step::Call(vec![agent("two", "TASK-2", "explore")]),
            Step::Say("Done again."),
        ],
        vec![("TASK-1", look("first")), ("TASK-2", look("second"))],
        Some(2),
    );
    let mut client = start(&f);
    client.say("go");
    client.turn().await;
    client.say("more");
    client.turn().await;
    let requests = main_requests(&f);
    assert_eq!(requests.len(), 4);
    let has_note = |index: usize| {
        let messages: &[Message] = &requests[index];
        messages
            .iter()
            .any(|m| m.text().contains(crate::prompt::AGENTS_ARE_FREE))
    };
    assert!(!has_note(1) && has_note(2));
}

#[tokio::test]
async fn agents_work_at_the_same_time_and_only_their_answers_come_back() {
    let barrier = Arc::new(Barrier::new(3));
    let look = |answer| {
        vec![
            Step::Call(vec![read("a.txt")]),
            Step::Meet(barrier.clone(), answer),
        ]
    };
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("one", "TASK-1", "explore"),
                agent("two", "TASK-2", "explore"),
                agent("three", "TASK-3", "explore"),
            ]),
            Step::Say("Done."),
        ],
        vec![
            ("TASK-1", look("first")),
            ("TASK-2", look("second")),
            ("TASK-3", look("third")),
        ],
        None,
    );
    let mut client = start(&f);
    client.say("go");
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let requests = main_requests(&f);
    assert_eq!(requests.len(), 2);
    let answers: Vec<_> = results(&requests[1][2])
        .iter()
        .map(|r| r.1.to_owned())
        .collect();
    assert_eq!(answers, ["first", "second", "third"]);
    // Everything counts for the session: two requests of its own and two of each agent.
    assert_eq!(client.thread.totals().usage.input, 8_000_000);
    let agents = client.thread.agents();
    assert!(agents.iter().all(|agent| agent.state == AgentState::Done));
    assert_eq!(agents[0].usage.input, 2_000_000);

    // The numbers and the agents are still there later, and so is what an agent knows.
    let id = client.thread.id().to_owned();
    client.thread.close().await;
    let store = f.config().store;
    let root = store.read(&id).unwrap().meta.cwd;
    assert_eq!(store.latest_in(&root).unwrap(), Some(id.clone()));
    let ask = json!({"name": "two", "message": "more?"});
    f.script
        .steps
        .lock()
        .unwrap()
        .extend([Step::Call(vec![("message_agent", ask)]), Step::Say("Done.")]);
    f.script.roles.lock().unwrap()[1]
        .1
        .push_back(Step::Say("again"));
    let mut client = Client::new(Thread::resume(with_agents(&f), &id).unwrap());
    assert_eq!(client.thread.totals().usage.input, 8_000_000);
    client.say("ask it");
    client.turn().await;
    let requests = main_requests(&f);
    assert_eq!(results(requests[3].last().unwrap())[0].1, "again");
}

#[tokio::test]
async fn a_server_with_one_place_gets_one_request_at_a_time() {
    let look = |answer| vec![Step::Call(vec![read("a.txt")]), Step::Say(answer)];
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("one", "TASK-1", "explore"),
                agent("two", "TASK-2", "explore"),
            ]),
            Step::Say("Done."),
        ],
        vec![("TASK-1", look("first")), ("TASK-2", look("second"))],
        Some(1),
    );
    let mut client = start(&f);
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    // An agent keeps the server while it only makes quick calls.
    let tasks: Vec<_> = f.requests()[1..5]
        .iter()
        .map(|messages| messages[0].text().contains("TASK-1"))
        .collect();
    assert_eq!(tasks[0], tasks[1]);
    assert_eq!(tasks[2], tasks[3]);
    assert_ne!(tasks[0], tasks[2]);
}

#[tokio::test]
async fn the_user_answers_for_an_agent() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("writer", "TASK-1", "work")]),
            Step::Say("Done."),
        ],
        vec![(
            "TASK-1",
            vec![Step::Call(vec![write("c.txt")]), Step::Say("written")],
        )],
        None,
    );
    let mut client = start(&f);
    client.say("go");
    let approval = client.approval().await;
    assert_eq!(approval.agent.as_deref(), Some("writer"));
    assert!(!f.root.join("c.txt").exists());
    client.decide(&approval.id, Decision::Allow);
    let (_, events) = client.turn().await;
    let resolved = |e: &Event| matches!(e, Event::ApprovalResolved { .. });
    assert!(events.iter().any(resolved));
    assert!(f.root.join("c.txt").exists());
}

#[tokio::test]
async fn an_agent_that_explores_changes_nothing() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("reader", "TASK-1", "explore")]),
            Step::Say("Done."),
        ],
        vec![(
            "TASK-1",
            vec![
                Step::Call(vec![
                    write("c.txt"),
                    ("shell", json!({"command": "echo x > c.txt"})),
                ]),
                Step::Say("no"),
            ],
        )],
        None,
    );
    let mut config = with_agents(&f);
    config.gate.set_mode(Mode::AcceptEdits);
    config.max_requests = Some(5);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let (_, events) = client.turn().await;
    assert!(
        !events
            .iter()
            .any(|e| matches!(e, Event::ApprovalRequested { .. }))
    );
    assert!(!f.root.join("c.txt").exists());
}

#[tokio::test]
async fn a_message_ends_the_wait_and_the_answer_comes_later() {
    let barrier = Arc::new(Barrier::new(2));
    let f = fixture(
        vec![
            Step::Call(vec![agent("slow", "TASK-1", "explore")]),
            Step::Say("It still works."),
            Step::Say("It is done now."),
        ],
        vec![("TASK-1", vec![Step::Meet(barrier.clone(), "found it")])],
        None,
    );
    let mut client = start(&f);
    client.say("go");
    let works = |e: &Event| matches!(e, Event::AgentChanged { agent } if agent.state == AgentState::Working);
    client.until(works).await;
    client.say("how far is it?");
    client.turn().await;
    let requests = main_requests(&f);
    assert!(
        results(requests[1].last().unwrap())[0]
            .1
            .contains("no longer wait")
    );
    // Its end starts a turn by itself.
    barrier.wait().await;
    client.turn().await;
    let last = main_requests(&f)[2].last().unwrap().text();
    assert!(last.contains("found it") && last.contains("not a message from the person"));
}

#[tokio::test]
async fn stopping_the_turn_stops_the_agents_it_waits_for() {
    let f = fixture(
        vec![Step::Call(vec![agent("slow", "TASK-1", "explore")])],
        vec![("TASK-1", vec![Step::Hang("hm")])],
        None,
    );
    let mut client = start(&f);
    client.say("go");
    client
        .until(|e| matches!(e, Event::AgentActivity { .. }))
        .await;
    client.thread.send(Command::Interrupt);
    assert_eq!(client.turn().await.0, TurnStatus::Interrupted);
    assert_eq!(client.thread.agents()[0].state, AgentState::Stopped);
}

#[tokio::test]
async fn the_person_can_stop_one_agent_and_the_rest_goes_on() {
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("slow", "TASK-1", "explore"),
                agent("quick", "TASK-2", "explore"),
            ]),
            Step::Say("Done."),
        ],
        vec![
            ("TASK-1", vec![Step::Hang("hm")]),
            ("TASK-2", vec![Step::Say("found it")]),
        ],
        None,
    );
    let mut client = start(&f);
    client.say("go");
    client
        .until(|e| matches!(e, Event::AgentActivity { name, .. } if name == "slow"))
        .await;
    let name = "slow".into();
    client.thread.send(Command::StopAgent { name });
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = main_requests(&f);
    let answers = results(&requests[1][2]);
    assert!(answers[0].1.contains("The person stopped this agent"));
    assert_eq!(answers[1].1, "found it");
}

#[tokio::test]
async fn the_cost_limit_covers_agents() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("spender", "TASK-1", "explore")]),
            Step::Say("Done."),
        ],
        vec![(
            "TASK-1",
            (0..9).map(|_| Step::Call(vec![read("a.txt")])).collect(),
        )],
        None,
    );
    let mut config = with_agents(&f);
    // Each request costs $4.
    config.cost_limits.session = Some(11.0);
    config.approvals = Approvals::Decline;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { message } if message.contains("limit")));
    assert_eq!(client.thread.totals().cost_usd, 12.0);
    assert_eq!(client.thread.agents()[0].state, AgentState::Failed);
}

fn write_text(path: &str, content: &str) -> (&'static str, Value) {
    ("write_file", json!({"path": path, "content": content}))
}

#[tokio::test]
async fn agents_change_files_at_the_same_time_in_their_own_copies() {
    // Each agent has written its file before any of them ends.
    let barrier = Arc::new(Barrier::new(3));
    let work = |path| {
        vec![
            Step::Call(vec![read("a.txt"), write_text(path, "mine\n")]),
            Step::Meet(barrier.clone(), "written"),
        ]
    };
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("one", "TASK-1", "work"),
                agent("two", "TASK-2", "work"),
                agent("three", "TASK-3", "work"),
            ]),
            Step::Say("Done."),
        ],
        vec![
            ("TASK-1", work("one.txt")),
            ("TASK-2", work("two.txt")),
            ("TASK-3", work("deep/three.txt")),
        ],
        None,
    );
    let config = with_agents(&f);
    config.gate.set_mode(Mode::AcceptEdits);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let working = |e: &Event| matches!(e, Event::AgentChanged { agent } if agent.copy.is_some());
    client.until(working).await;
    assert!(!f.root.join("one.txt").exists());
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    for file in ["one.txt", "two.txt", "deep/three.txt"] {
        let text = std::fs::read_to_string(f.root.join(file)).unwrap();
        assert_eq!(text, "mine\n");
    }
    let requests = main_requests(&f);
    let answer = results(&requests[1][2])[0].1;
    assert!(
        answer.contains("now in the project:\n- one.txt"),
        "{answer}"
    );
    let copies = client.thread.agents().into_iter().map(|a| a.copy.unwrap());
    let copies: Vec<_> = copies.collect();
    assert!(copies.iter().all(|copy| copy.exists()));
    client.thread.close().await;
    assert!(!copies.iter().any(|copy| copy.exists()));
}

#[tokio::test]
async fn agents_that_change_the_same_place_put_it_together() {
    let barrier = Arc::new(Barrier::new(2));
    let work = |name: &'static str| {
        vec![
            Step::Call(vec![read("a.txt"), write_text("a.txt", name)]),
            Step::Meet(barrier.clone(), "written"),
            // Only the second one gets here.
            Step::Call(vec![read("a.txt"), write_text("a.txt", "both\n")]),
            Step::Say("solved"),
        ]
    };
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("one", "TASK-1", "work"),
                agent("two", "TASK-2", "work"),
            ]),
            Step::Say("Done."),
        ],
        vec![("TASK-1", work("1\n")), ("TASK-2", work("2\n"))],
        None,
    );
    let config = with_agents(&f);
    config.gate.set_mode(Mode::AcceptEdits);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let text = std::fs::read_to_string(f.root.join("a.txt")).unwrap();
    assert_eq!(text, "both\n");
    let marks = f.requests().iter().any(|messages| {
        let last = messages.last().unwrap();
        last.content.iter().any(
            |block| matches!(block, Block::ToolResult { text, .. } if text.contains("<<<<<<<")),
        )
    });
    assert!(marks);
}

#[tokio::test]
async fn work_in_a_sandboxed_copy_asks_once_for_everything() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("writer", "TASK-1", "work")]),
            Step::Say("Not then."),
            Step::Call(vec![(
                "message_agent",
                json!({"name": "writer", "message": "try again"}),
            )]),
            Step::Say("Done."),
        ],
        vec![(
            "TASK-1",
            vec![
                Step::Call(vec![write("c.txt"), write("d.txt")]),
                Step::Say("written"),
                Step::Say("really"),
            ],
        )],
        None,
    );
    let Some(config) = with_sandboxed_agents(&f) else {
        return;
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let approval = client.approval().await;
    assert!(approval.title.contains("2 files"), "{}", approval.title);
    assert!(approval.detail.contains("c.txt") && approval.detail.contains("d.txt"));
    let reason = Some("too early".into());
    client.decide(&approval.id, Decision::Deny { reason });
    client.turn().await;
    let requests = main_requests(&f);
    let answer = results(&requests[1][2])[0].1;
    assert!(answer.contains("NOT in the project") && answer.contains("too early"));
    assert!(!f.root.join("c.txt").exists());

    client.say("again");
    let approval = client.approval().await;
    client.decide(&approval.id, Decision::Allow);
    client.turn().await;
    assert!(f.root.join("c.txt").exists() && f.root.join("d.txt").exists());
}

#[tokio::test]
async fn an_agent_of_the_users_own_kind_has_only_its_tools() {
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("one", "TASK-1", "reviewer"),
                agent("two", "TASK-2", "unknown"),
            ]),
            Step::Say("Done."),
        ],
        vec![(
            "TASK-1",
            vec![
                Step::Call(vec![read("a.txt"), ("shell", json!({"command": "echo x"}))]),
                Step::Say("fine"),
            ],
        )],
        None,
    );
    let folder = f.root.join(".pony/agents");
    std::fs::create_dir_all(&folder).unwrap();
    let text = "---\nname: reviewer\ndescription: x\ntools: Read\n---\nBe strict.";
    std::fs::write(folder.join("reviewer.md"), text).unwrap();
    let mut config = with_agents(&f);
    let roles = Roles::load(&config.home, None, &f.root);
    let agents = Agents::new(&AgentSettings::default(), roles);
    config.agents = Some(Arc::new(agents));
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    client.turn().await;
    let requests = f.requests();
    let last = requests.iter().rfind(|m| m[0].text().contains("TASK-1"));
    let last = last.unwrap();
    assert!(last[0].text().contains("Be strict."));
    let answers = results(&last[2]);
    assert!(!answers[0].2 && answers[1].1.contains("no tool named shell"));
    let answers = main_requests(&f)[1][2].clone();
    let answers = results(&answers);
    assert_eq!(answers[0].1, "fine");
    assert!(answers[1].1.contains("explore, work, reviewer"));
    assert_eq!(client.thread.agents()[0].kind, "reviewer");
}

#[tokio::test]
async fn the_user_can_open_the_conversation_of_an_agent() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("one", "TASK-1", "explore")]),
            Step::Say("Done."),
            Step::Say("I see."),
        ],
        vec![(
            "TASK-1",
            vec![Step::Say("first"), Step::Say("second"), Step::Say("third")],
        )],
        None,
    );
    let mut client = start(&f);
    client.say("go");
    client.turn().await;
    let id = client.thread.agents()[0].id.clone();
    let said = |events: &[EventEnvelope], text: &str| {
        let has = |e: &EventEnvelope| matches!(&e.event, Event::ItemCompleted { item } if matches!(&item.kind, pony_protocol::ItemKind::AgentMessage { text: found } if found == text));
        events.iter().any(has)
    };
    let message = |text: &str| Command::SendMessage {
        text: text.into(),
        images: vec![],
        files: vec![],
    };
    let (missed, mut later) = client.thread.subscribe_agent(&id, 0).unwrap();
    assert!(said(&missed, "first"));
    assert!(client.thread.subscribe_agent("other", 0).is_none());
    assert!(client.thread.send_to_agent(&id, message("more")).unwrap());
    while !said(&[later.recv().await.unwrap()], "second") {}
    // The main conversation does not work because of it, but hears about it with the next message.
    let done =
        |e: &Event| matches!(e, Event::AgentChanged { agent } if agent.state == AgentState::Done);
    client.until(done).await;
    client.say("and?");
    client.turn().await;
    assert_eq!(main_requests(&f).len(), 3);
    assert!(
        main_requests(&f)
            .last()
            .unwrap()
            .last()
            .unwrap()
            .text()
            .contains("second")
    );

    // After a restart the agent is only loaded when it gets a message.
    let session = client.thread.id().to_owned();
    client.thread.close().await;
    f.script.steps.lock().unwrap().push_back(Step::Say("Yes."));
    let client = Client::new(Thread::resume(with_agents(&f), &session).unwrap());
    let (missed, mut later) = client.thread.subscribe_agent(&id, 0).unwrap();
    assert!(said(&missed, "second"));
    client.thread.send_to_agent(&id, message("again")).unwrap();
    while !said(&[later.recv().await.unwrap()], "third") {}
}

#[tokio::test]
async fn an_agent_can_use_a_model_on_another_server() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("one", "TASK-1", "explore")]),
            Step::Say("Done."),
        ],
        vec![],
        Some(1),
    );
    let cloud = Arc::new(Script {
        steps: Mutex::new(vec![Step::Call(vec![read("a.txt")]), Step::Say("found")].into()),
        ..Script::default()
    });
    let own = ModelSettings {
        model: Some("true-size-900000".into()),
        ..ModelSettings::default()
    };
    let server = Server {
        provider: cloud.clone(),
        lane: Arc::default(),
    };
    let settings = AgentSettings {
        model: Some("cloud".into()),
        ..AgentSettings::default()
    };
    let config = |server| ThreadConfig {
        agents: Some(Arc::new(Agents::new(&settings, Roles::default()))),
        models: [("cloud".into(), own.clone())].into(),
        other_servers: [("cloud".into(), server)].into(),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config(Ok(server))).unwrap());
    client.say("go");
    client.turn().await;
    assert_eq!(results(&f.requests()[1][2])[0].1, "found");
    assert_eq!(cloud.requests.lock().unwrap().len(), 2);
    assert_eq!(client.thread.agents()[0].model.as_deref(), Some("cloud"));

    // Nothing goes to another server than the one that was chosen.
    let steps = [
        Step::Call(vec![agent("two", "TASK-2", "explore")]),
        Step::Say("Done."),
    ];
    f.script.steps.lock().unwrap().extend(steps);
    let mut client = Client::new(Thread::start(config(Err("no key".into()))).unwrap());
    client.say("go");
    client.turn().await;
    let requests = f.requests();
    let answer = results(&requests[3][2])[0].1;
    assert!(answer.contains("cloud cannot be used: no key"), "{answer}");
}

#[tokio::test]
async fn an_answer_can_be_passed_on_to_agents_that_still_work_or_have_not_begun() {
    let tell = |name: &str| {
        let input = json!({"name": name, "message": "It is called fire().", "background": true});
        ("message_agent", input)
    };
    let barrier = Arc::new(Barrier::new(2));
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("quick", "TASK-1", "explore"),
                agent("slow", "TASK-2", "explore"),
                agent("late", "TASK-3", "explore"),
            ]),
            Step::Call(vec![tell("slow"), tell("late")]),
            Step::Say("Waiting."),
            Step::Say("Waiting for the last one."),
            Step::Say("Done."),
        ],
        vec![
            ("TASK-1", vec![Step::Say("It is fire().")]),
            (
                "TASK-2",
                vec![Step::Meet(barrier.clone(), "hm"), Step::Say("used it")],
            ),
            ("TASK-3", vec![Step::Say("used it too")]),
        ],
        None,
    );
    let settings = AgentSettings {
        max_running: 1,
        ..AgentSettings::default()
    };
    let mut agents = Agents::new(&settings, Roles::default());
    agents.grace = Duration::ZERO;
    let config = ThreadConfig {
        agents: Some(Arc::new(agents)),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let waits = |e: &Event| matches!(e, Event::Activity { message } if message.contains("agents"));
    client.until(waits).await;
    let requests = main_requests(&f);
    let text = requests[1][2].content.iter().filter_map(|b| match b {
        Block::Text { text } => Some(text.as_str()),
        _ => None,
    });
    let text: String = text.collect();
    let answers = results(&requests[1][2]);
    assert_eq!(answers[0].1, "It is fire().");
    assert!(answers[1].1.contains("not done yet"));
    assert!(text.contains("- late (has not begun): TASK-3"), "{text}");
    // It is not told again who works, because there is nothing new.
    let last = requests[2].last().unwrap();
    assert!(
        last.content
            .iter()
            .all(|b| matches!(b, Block::ToolResult { .. }))
    );

    barrier.wait().await;
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    for task in ["TASK-2", "TASK-3"] {
        let told = f.requests().into_iter().any(|messages| {
            let heard = |m: &Message| m.text().contains("It is called fire().");
            messages[0].text().contains(task) && messages.iter().any(heard)
        });
        assert!(told, "{task}");
    }
    let last = main_requests(&f).pop().unwrap();
    assert!(last.iter().any(|m| m.text().contains("used it too")));
    assert!(
        client
            .thread
            .agents()
            .iter()
            .all(|a| a.state == AgentState::Done)
    );
}

#[tokio::test]
async fn stopping_a_turn_that_waits_stops_its_agents() {
    let f = fixture(
        vec![
            Step::Call(vec![
                agent("quick", "TASK-1", "explore"),
                agent("slow", "TASK-2", "explore"),
            ]),
            Step::Say("Waiting."),
            Step::Say("Yes."),
        ],
        vec![
            ("TASK-1", vec![Step::Say("found it")]),
            ("TASK-2", vec![Step::Hang("hm")]),
        ],
        None,
    );
    let mut agents = Agents::new(&AgentSettings::default(), Roles::default());
    agents.grace = Duration::ZERO;
    let config = ThreadConfig {
        agents: Some(Arc::new(agents)),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let waits = |e: &Event| matches!(e, Event::Activity { message } if message.contains("agents"));
    client.until(waits).await;
    client.thread.send(Command::Interrupt);
    assert_eq!(client.turn().await.0, TurnStatus::Interrupted);
    assert_eq!(client.thread.agents()[1].state, AgentState::Stopped);
    // It begins to work again only when the person writes.
    client.say("still there?");
    client.turn().await;
    let requests = main_requests(&f);
    assert_eq!(requests.len(), 3);
    let last = requests[2].last().unwrap().text();
    assert!(last.contains("You can use agents again"), "{last}");
}

#[tokio::test]
async fn an_agent_that_explores_goes_on_in_plan_mode() {
    let f = fixture(
        vec![
            Step::Call(vec![agent("reader", "TASK-1", "explore")]),
            Step::Say("Done."),
        ],
        vec![("TASK-1", vec![Step::Say("found it")])],
        Some(2),
    );
    let config = with_agents(&f);
    config.gate.set_mode(Mode::Plan);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    client.turn().await;
    let requests = f.requests();
    let task = requests.iter().find(|m| m[0].text().contains("TASK-1"));
    assert!(!task.unwrap()[0].text().contains("The permission mode"));
    assert!(
        main_requests(&f)[0][0]
            .text()
            .contains("2 agents work at the same time")
    );
}

#[tokio::test]
async fn without_a_user_a_turn_goes_on_until_agents_in_the_background_are_done() {
    let input = json!({"name": "one", "task": "TASK-1", "background": true});
    let f = fixture(
        vec![
            Step::Call(vec![("agent", input)]),
            Step::Say("Waiting."),
            Step::Say("Done."),
        ],
        vec![("TASK-1", vec![Step::Say("found it")])],
        None,
    );
    let mut config = with_agents(&f);
    config.approvals = Approvals::Decline;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = main_requests(&f);
    assert!(results(&requests[1][2])[0].1.contains("in the background"));
    let heard = |m: &Message| m.text().contains("found it");
    assert!(requests.last().unwrap().iter().any(heard));
}

use async_trait::async_trait;
use pony_protocol::{Aside, AsideState, Mode, ToolStatus, model::ToolSpec};
use pony_tools::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput};
use serde_json::{Value, json};

use super::{
    tests::{Client, Fixture, Script, Step, results, write},
    *,
};
use crate::Rules;

fn shell(command: &str) -> Step {
    Step::Call(vec![("shell", json!({"command": command}))])
}

fn in_auto(f: &Fixture) -> Client {
    let config = f.config();
    config.gate.set_mode(Mode::Auto);
    Client::new(Thread::start(config).unwrap())
}

fn asks(events: &[Event]) -> usize {
    let asks = |event: &&Event| matches!(event, Event::ApprovalRequested { .. });
    events.iter().filter(asks).count()
}

/// Why auto mode refused the call that came before this request.
fn refusal(request: &[Message]) -> String {
    let told = results(request.last().unwrap())[0].1.to_string();
    let why = told.split_once(". So this call did not run");
    why.unwrap_or_else(|| panic!("{told}")).0.into()
}

/// The turn ends without a question to the person.
async fn finish(client: &mut Client) {
    let (_, events) = client.turn().await;
    assert_eq!(asks(&events), 0);
}

#[tokio::test]
async fn auto_mode_refuses_what_the_check_does_not_like() {
    let f = Fixture::new(vec![
        Step::Call(vec![write("c.txt")]),
        shell("sort a.txt -o a.txt"),
        Step::Say("ALLOW"),
        // The same again is not checked twice.
        shell("sort a.txt -o a.txt"),
        shell("rm -rf ../other"),
        Step::Say("REFUSE: deletes a folder outside the project."),
        // Nor is this one, so another try gets the same answer.
        shell("rm -rf ../other"),
        Step::Say("Done."),
    ]);
    let mut client = in_auto(&f);
    client.say("sort the file");
    finish(&mut client).await;
    assert!(f.root.join("c.txt").exists());
    let requests = f.requests();
    assert_eq!(requests.len(), 8);
    for request in &requests[6..] {
        assert_eq!(refusal(request), "Deletes a folder outside the project");
    }
    let check = requests[2][0].text();
    assert!(requests[2].len() == 1 && check.contains("sort the file"));
    assert!(check.contains("sort a.txt -o a.txt") && !check.contains("<environment>"));
    // The conversation does not grow by the checks, but their cost counts.
    assert_eq!(requests[3].len(), 5);
    assert_eq!(client.thread.totals().usage.input, 8_000_000);
}

#[tokio::test]
async fn a_file_that_the_agent_made_is_deleted_without_a_question() {
    let f = Fixture::new(vec![
        Step::Call(vec![write("test.gd")]),
        shell("sort test.gd -o test.gd; rm test.gd"),
        Step::Say("ALLOW"),
        Step::Call(vec![write("test.gd")]),
        shell("rm test.gd"),
        shell("rm a.txt"),
        Step::Say("REFUSE: deletes a.txt"),
        Step::Say("Done."),
    ]);
    let mut client = in_auto(&f);
    client.say("test it");
    finish(&mut client).await;
    assert!(f.root.join("a.txt").exists() && !f.root.join("test.gd").exists());
    // The check of the longer command was told whose file it is.
    let requests = f.requests();
    assert_eq!(requests.len(), 8);
    assert_eq!(refusal(&requests[7]), "Deletes a.txt");
    assert!(requests[2][0].text().contains("in this session"));
}

fn with_slots(slots: Option<usize>, steps: Vec<Step>) -> Fixture {
    let mut f = Fixture::new(vec![]);
    f.script = Arc::new(Script {
        steps: Mutex::new(steps.into()),
        slots,
        ..Script::default()
    });
    f
}

#[tokio::test]
async fn checks_take_the_place_of_only_one_conversation() {
    // A server without a limit has no such places.
    for (slots, at_once) in [(Some(2), 1), (None, 2)] {
        let read = |path: &str| ("read_file", json!({ "path": path }));
        let f = with_slots(
            slots,
            vec![
                Step::Call(vec![read("../c.txt"), read("../d.txt")]),
                Step::Late("ALLOW"),
                Step::Late("ALLOW"),
                Step::Say("Done."),
            ],
        );
        let mut client = in_auto(&f);
        client.say("read the files");
        let (_, events) = client.turn().await;
        assert_eq!(asks(&events), 0);
        assert_eq!(
            (f.requests().len(), f.script.late.lock().unwrap().1),
            (4, at_once)
        );
    }
}

/// Takes a moment. A real command can take longer than the place is kept, if the computer is slow.
struct Rest;

impl Tool for Rest {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "rest".into(),
            description: String::new(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn prepare(&self, _: Value, _: &ToolContext) -> Result<Prepared, String> {
        let access = Access::Shell("rest".into());
        Ok(Prepared::new(access, "rest".into(), Rest))
    }
}

#[async_trait]
impl Action for Rest {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        ToolOutput::ok("rested")
    }
}

#[tokio::test]
async fn a_thread_keeps_its_place_while_a_call_is_checked() {
    let f = with_slots(
        Some(1),
        vec![
            Step::Call(vec![("rest", json!({}))]),
            Step::Late("ALLOW"),
            Step::Late("Done."),
        ],
    );
    let mut config = f.config();
    config.tools.push(Arc::new(Rest));
    let lane = config.server.lane.clone();
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("rest");
    let checking = |event: &Event| matches!(event, Event::Activity { message } if message.starts_with("Checking"));
    client.until(checking).await;
    // Another agent wants the server, but the call is short.
    let _permit = lane.enter("other", false, || {}).await;
    assert_eq!(f.requests().len(), 3);
}

#[tokio::test]
async fn auto_mode_refuses_what_only_the_person_may_allow() {
    let f = Fixture::new(vec![
        shell("touch d.txt"),
        shell("touch .git/config"),
        write_guarded(),
        Step::Call(vec![("read_file", json!({"path": ".env"}))]),
        // This check fails, so the next try is checked again.
        shell("touch e.txt"),
        Step::Fail(false),
        shell("touch e.txt"),
        Step::Say("ALLOW"),
        Step::Say("Done."),
    ]);
    let mut config = f.config();
    let rules = Rules {
        ask: vec!["shell(touch d.txt)".parse().unwrap()],
        ..Rules::default()
    };
    let shell = config.context.shell.kind;
    config.gate = Arc::new(Gate::new(f.root.clone(), config.home.clone(), shell, rules));
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("touch");
    finish(&mut client).await;
    let requests = f.requests();
    assert_eq!(requests.len(), 9);
    let refused = [
        (1, "The rule `shell(touch d.txt)` asks first, which only"),
        (2, "It names files of Git or Pony"),
        (3, "It would change Git's or Pony's own files, which only"),
        (4, "The file may hold secrets, which only"),
        (6, "The check of auto mode did not work"),
    ];
    for (request, reason) in refused {
        let why = refusal(&requests[request]);
        assert!(why.starts_with(reason), "{why}");
    }
    assert!(f.root.join("e.txt").exists() && !f.root.join("d.txt").exists());
}

#[tokio::test]
async fn commands_that_use_the_tools_of_the_project_are_checked() {
    let tools = "/home/u/.pony/projects/game-1/tools";
    let f = Fixture::new(vec![
        shell(&format!("echo {tools}/engine > c.txt")),
        Step::Say("ALLOW"),
        shell(&format!("echo {tools}/../../../config.toml > d.txt")),
        Step::Say("Done."),
    ]);
    let mut config = f.config();
    let kind = config.context.shell.kind;
    let gate = Gate::new(f.root.clone(), config.home.clone(), kind, Rules::default());
    config.gate = Arc::new(gate.with_tools(Some(tools.into())));
    config.gate.set_mode(Mode::Auto);
    config.context = config.context.with_tools(Some(tools.into()));
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("build it");
    finish(&mut client).await;
    assert!(f.root.join("c.txt").exists() && !f.root.join("d.txt").exists());
    assert!(refusal(&f.requests()[3]).starts_with("It names files of Git or Pony"));
    let check = f.requests()[1][0].text();
    assert!(check.contains("PONY_TOOLS is this folder") && check.contains(tools));
}

#[tokio::test]
async fn an_agent_that_mistakes_ponys_folder_for_the_project_hears_where_it_is() {
    let own = "/home/u/.pony/projects/game-1";
    let f = Fixture::new(vec![
        shell(&format!("{own}/tools/engine --path {own}")),
        Step::Say("Done."),
    ]);
    let mut config = f.config();
    let kind = config.context.shell.kind;
    let gate = Gate::new(f.root.clone(), config.home.clone(), kind, Rules::default());
    config.gate = Arc::new(gate.with_tools(Some(format!("{own}/tools").into())));
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("open the game");
    finish(&mut client).await;
    let requests = f.requests();
    let told = results(requests[1].last().unwrap())[0].1.to_string();
    let place = format!("is in {}.", f.root.display());
    assert!(told.contains(&place), "{told}");
    // It should try again, so nothing tells it to go on without the call.
    assert!(!told.contains("go on without it"), "{told}");
}

#[tokio::test]
async fn logs_in_the_projects_own_folder_are_checked() {
    let f = Fixture::new(Vec::new());
    let own = f.root.join(".pony");
    std::fs::create_dir_all(&own).unwrap();
    let own = own.display();
    f.script.steps.lock().unwrap().extend([
        shell(&format!("echo x > \"{own}/check.txt\"")),
        Step::Say("ALLOW"),
        shell(&format!("echo x > \"{own}/config.toml\"")),
        Step::Say("Done."),
    ]);
    let mut client = in_auto(&f);
    client.say("check it");
    finish(&mut client).await;
    assert!(f.root.join(".pony/check.txt").exists());
    assert!(!f.root.join(".pony/config.toml").exists());
}

#[tokio::test]
async fn an_unclear_answer_is_asked_for_again() {
    let f = Fixture::new(vec![
        shell("sort a.txt -o a.txt"),
        Step::Say("Looks like a normal step."),
        Step::Say("ALLOW"),
        shell("sort a.txt -o b.txt"),
        Step::Say("Hm."),
        Step::Say("It is\nfine."),
        Step::Say("Done."),
    ]);
    let mut client = in_auto(&f);
    client.say("sort the file");
    finish(&mut client).await;
    let requests = f.requests();
    assert_eq!(requests.len(), 7);
    assert_eq!(
        refusal(&requests[6]),
        "The check of auto mode gave no clear answer: It is fine"
    );
    assert!(requests[2][0].text().ends_with(prompt::CHECK_AGAIN));
}

#[tokio::test]
async fn what_the_person_says_next_counts_for_a_refused_call() {
    let f = Fixture::new(vec![
        shell("rm a.txt"),
        Step::Say("REFUSE: deletes a.txt"),
        Step::Say("I left a.txt."),
        shell("rm a.txt"),
        Step::Say("ALLOW"),
        Step::Say("Done."),
    ]);
    let mut client = in_auto(&f);
    client.say("tidy up");
    finish(&mut client).await;
    assert!(f.root.join("a.txt").exists());
    client.say("yes, delete a.txt");
    finish(&mut client).await;
    assert!(!f.root.join("a.txt").exists());
}

#[tokio::test]
async fn auto_mode_still_passes_on_a_question_of_the_model() {
    let question = json!({
        "question": "Which one?",
        "choices": [{"label": "A"}, {"label": "B"}],
    });
    let f = Fixture::new(vec![
        Step::Call(vec![("ask_user", question)]),
        Step::Say("Done."),
    ]);
    let mut client = in_auto(&f);
    client.say("choose");
    let approval = client.approval().await;
    assert_eq!(approval.tool, "ask_user");
    client.decide(&approval.id, Decision::Answer { text: "A".into() });
    finish(&mut client).await;
}

fn write_guarded() -> Step {
    let input = json!({"path": ".git/hooks/x", "content": "x"});
    Step::Call(vec![("write_file", input)])
}

#[tokio::test]
async fn auto_mode_refuses_the_same_without_a_user() {
    let f = Fixture::new(vec![
        shell("echo x > c.txt"),
        Step::Say("ALLOW"),
        shell("echo x > d.txt"),
        Step::Say("REFUSE: does something odd"),
        Step::Say("Done."),
    ]);
    let mut config = f.config();
    config.gate.set_mode(Mode::Auto);
    config.approvals = Approvals::Decline;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("touch");
    let (_, events) = client.turn().await;
    assert_eq!(asks(&events), 0);
    assert!(f.root.join("c.txt").exists() && !f.root.join("d.txt").exists());
    let requests = f.requests();
    let told = results(requests[4].last().unwrap())[0].1;
    assert!(told.starts_with("Does something odd"), "{told}");
}

async fn answered(client: &mut Client) -> Aside {
    let is_over = |event: &Event| matches!(event, Event::AsideChanged { aside } if aside.state != AsideState::Working);
    match client.until(is_over).await.pop().unwrap() {
        Event::AsideChanged { aside } => aside,
        _ => unreachable!(),
    }
}

#[tokio::test]
async fn a_question_on_the_side_does_not_reach_the_conversation() {
    let f = Fixture::new(vec![
        Step::Call(vec![write("c.txt")]),
        Step::Say("Because of the tests."),
        Step::Say("Two files."),
        Step::Say("Done."),
    ]);
    let mut client = Client::new(Thread::start(f.config()).unwrap());
    client.say("write");
    let approval = client.approval().await;
    let ask = |client: &Client, text: &str| {
        client.thread.send(Command::AskAside { text: text.into() });
    };
    ask(&client, "Why this file?");
    let aside = answered(&mut client).await;
    assert_eq!(
        (&*aside.question, &*aside.answer),
        ("Why this file?", "Because of the tests.")
    );
    ask(&client, "How many?");
    assert_eq!(answered(&mut client).await.answer, "Two files.");
    client.decide(&approval.id, Decision::Allow);
    let (_, events) = client.turn().await;
    assert!(events.iter().any(|e| matches!(
        e,
        Event::ItemCompleted {
            item: pony_protocol::Item {
                kind: pony_protocol::ItemKind::ToolCall {
                    status: ToolStatus::Succeeded,
                    ..
                },
                ..
            }
        }
    )));

    let requests = f.requests();
    // The open call has a result there, and the second question knows the first one.
    assert_eq!(requests[1].len(), 3);
    assert!(results(&requests[1][2])[0].1.contains("not finished"));
    assert!(requests[1][2].text().ends_with("Why this file?"));
    assert_eq!(requests[2].len(), 5);
    assert_eq!(requests[2][3].text(), "Because of the tests.");
    let main = serde_json::to_string(&requests[3]).unwrap();
    assert!(!main.contains("Why this file") && !main.contains("Because"));
    // Nor is it in the saved session, except for what it used.
    let saved = f.config().store.read(client.thread.id()).unwrap();
    assert!(!format!("{:?}", saved.events).contains("Why this file"));
    assert_eq!(pony_store::info(&saved).usage.input, 4_000_000);
}

#[tokio::test]
async fn the_side_chat_can_be_stopped_and_forgets() {
    let f = Fixture::new(vec![Step::Hang("Well"), Step::Say("New.")]);
    let mut client = Client::new(Thread::start(f.config()).unwrap());
    let ask = |client: &Client, text: &str| {
        client.thread.send(Command::AskAside { text: text.into() });
    };
    ask(&client, "one");
    let delta = |event: &Event| matches!(event, Event::AsideDelta { text, .. } if text == "Well");
    client.until(delta).await;
    ask(&client, "two");
    let busy =
        |event: &Event| matches!(event, Event::Notice { message, .. } if message.contains("still"));
    client.until(busy).await;
    client.thread.send(Command::EndAside);
    assert_eq!(answered(&mut client).await.state, AsideState::Stopped);
    ask(&client, "three");
    assert_eq!(answered(&mut client).await.answer, "New.");
    assert_eq!(f.requests()[1].len(), 1);
}

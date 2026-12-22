//! Sub-agents, with a scripted model.

use pony_protocol::AgentState;
use serde_json::{Value, json};
use tokio::sync::Barrier;

use super::{
    tests::{Client, Fixture, Script, Step, read, results, write},
    *,
};

fn fixture(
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

fn with_agents(f: &Fixture) -> ThreadConfig {
    ThreadConfig {
        agents: Some(Arc::new(Agents::new(4))),
        ..f.config()
    }
}

fn start(f: &Fixture) -> Client {
    Client::new(Thread::start(with_agents(f)).unwrap())
}

fn agent(name: &str, task: &str, kind: &str) -> (&'static str, Value) {
    ("agent", json!({"name": name, "task": task, "kind": kind}))
}

fn main_requests(f: &Fixture) -> Vec<Vec<Message>> {
    let mut requests = f.requests();
    requests.retain(|messages| messages[0].text().ends_with("go"));
    requests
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
    config.max_cost_usd = Some(11.0);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { message } if message.contains("limit")));
    assert_eq!(client.thread.totals().cost_usd, 12.0);
    assert_eq!(client.thread.agents()[0].state, AgentState::Failed);
}

//! Auto mode and the work of sub-agents.

use pony_protocol::Mode;

use super::{
    agent_tests::{agent, fixture, main_requests, with_sandboxed_agents},
    tests::{Client, Step, results, write},
    *,
};
use crate::Rules;

#[tokio::test]
async fn auto_mode_does_not_ask_about_the_work_of_an_agent() {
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
    let Some(mut config) = with_sandboxed_agents(&f) else {
        return;
    };
    let rules = Rules {
        ask: vec!["edit(c.txt)".parse().unwrap()],
        ..Rules::default()
    };
    let shell = config.context.shell.kind;
    config.gate = Arc::new(Gate::new(f.root.clone(), config.home.clone(), shell, rules));
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let (_, events) = client.turn().await;
    let asks = |event: &Event| matches!(event, Event::ApprovalRequested { .. });
    assert!(!events.iter().any(asks));
    let requests = main_requests(&f);
    let answer = results(&requests[1][2])[0].1;
    assert!(answer.contains("NOT in the project"), "{answer}");
    assert!(answer.contains("The rule `edit(c.txt)`"), "{answer}");
    assert!(!f.root.join("c.txt").exists());
}

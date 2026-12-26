//! Commands that auto mode keeps in the sandbox although the model asked to leave it.

use pony_protocol::Mode;
use serde_json::{Value, json};

use super::{
    agent_tests::with_sandboxed_agents,
    tests::{Client, Fixture, Step, results},
    *,
};
use crate::Rules;

fn outside(command: &str) -> (&'static str, Value) {
    let input = json!({"command": command, "outside_sandbox": true});
    ("shell", input)
}

/// `None` if this computer has no sandbox.
fn in_auto(f: &Fixture, rules: Rules) -> Option<Client> {
    let mut config = with_sandboxed_agents(f)?;
    let shell = config.context.shell.kind;
    let keeps = config.context.sandbox.as_ref().unwrap().keeps();
    let gate = Gate::new(f.root.clone(), config.home.clone(), shell, rules).with_kept(keeps);
    config.gate = Arc::new(gate);
    config.gate.set_mode(Mode::Auto);
    Some(Client::new(Thread::start(config).unwrap()))
}

#[tokio::test]
async fn a_command_that_may_not_leave_the_sandbox_runs_in_it() {
    let f = Fixture::new(vec![
        Step::Call(vec![outside("echo made > made.txt")]),
        Step::Say("REFUSE: deletes files."),
        // This one is refused inside too, because it changes the history of the project.
        Step::Call(vec![outside("git commit --amend")]),
        Step::Say("REFUSE: rewrites a commit."),
        Step::Say("Done."),
    ]);
    let Some(mut client) = in_auto(&f, Rules::default()) else {
        return;
    };
    client.say("go");
    client.turn().await;
    assert!(f.root.join("made.txt").exists());
    let requests = f.requests();
    let first = results(requests[2].last().unwrap())[0].1.to_owned();
    assert!(first.contains("so it ran inside it"), "{first}");
    let second = results(requests[4].last().unwrap())[0].1.to_owned();
    assert!(second.contains("this call did not run"), "{second}");
}

#[tokio::test]
async fn a_rule_against_leaving_the_sandbox_is_not_worked_around() {
    let f = Fixture::new(vec![
        Step::Call(vec![outside("echo made > made.txt")]),
        Step::Say("Done."),
    ]);
    let rules = Rules {
        deny: vec!["unsandboxed".parse().unwrap()],
        ..Rules::default()
    };
    let Some(mut client) = in_auto(&f, rules) else {
        return;
    };
    client.say("go");
    client.turn().await;
    assert!(!f.root.join("made.txt").exists());
}

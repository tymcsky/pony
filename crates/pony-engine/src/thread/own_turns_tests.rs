use std::time::Duration;

use pony_tools::ShellKind;
use serde_json::json;

use super::{
    tests::{Client, Fixture, Step},
    *,
};

/// A command in the background that ends once the file `go` is there.
fn waiting(f: &Fixture) -> Step {
    let command = match f.config().context.shell.kind {
        ShellKind::Posix => "until [ -e go ]; do sleep 0.05; done",
        ShellKind::PowerShell => "while (!(Test-Path go)) { Start-Sleep -Milliseconds 50 }",
    };
    Step::Call(vec![(
        "shell",
        json!({"command": command, "background": true}),
    )])
}

/// Starts a session in which the command runs, and the steps that come after it.
async fn start(f: &Fixture, steps: Vec<Step>) -> Client {
    {
        let mut script = f.script.steps.lock().unwrap();
        script.push_back(waiting(f));
        script.extend(steps);
    }
    let mut client = Client::new(Thread::start(f.config()).unwrap());
    client.say("build it");
    let approval = client.approval().await;
    client.decide(&approval.id, Decision::Allow);
    client
}

fn end_command(f: &Fixture) {
    std::fs::write(f.root.join("go"), "").unwrap();
}

fn says_that_it_ended(event: &Event) -> bool {
    matches!(event, Event::Notice { message, .. } if message.starts_with("Background command 1 ended"))
}

/// Waits for the end of the command, and long enough for a turn that should not start.
async fn stays_quiet(f: &Fixture, client: &mut Client) {
    let requests = f.requests().len();
    client.until(says_that_it_ended).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.requests().len(), requests);
}

#[tokio::test]
async fn the_end_of_a_command_starts_a_turn() {
    let f = Fixture::new(vec![]);
    let mut client = start(&f, vec![Step::Say("It runs."), Step::Say("It is done.")]).await;
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    end_command(&f);
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    assert_eq!(requests.len(), 3);
    let told = requests[2].last().unwrap().text();
    assert!(
        told.contains("Background command 1 ended (exit code 0)."),
        "{told}"
    );
    // It is told only once.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(f.requests().len(), 3);
}

#[tokio::test]
async fn after_stop_the_end_of_a_command_waits_for_the_user() {
    let f = Fixture::new(vec![]);
    let mut client = start(&f, vec![Step::Hang("Let me"), Step::Say("Yes.")]).await;
    client.until(|e| matches!(e, Event::ItemDelta { .. })).await;
    client.thread.send(Command::Interrupt);
    assert_eq!(client.turn().await.0, TurnStatus::Interrupted);
    end_command(&f);
    stays_quiet(&f, &mut client).await;

    client.say("is it done?");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let told = f.requests().last().unwrap().last().unwrap().text();
    assert!(told.contains("Background command 1 ended"), "{told}");
}

#[tokio::test]
async fn work_that_was_undone_does_not_go_on() {
    let f = Fixture::new(vec![]);
    let mut client = start(&f, vec![Step::Say("It runs.")]).await;
    client.turn().await;
    client.thread.send(Command::Undo {
        conversation: false,
    });
    client
        .until(|e| matches!(e, Event::FilesRestored { .. }))
        .await;
    end_command(&f);
    stays_quiet(&f, &mut client).await;
}

#[tokio::test]
async fn a_command_that_the_user_stops_starts_no_turn() {
    let f = Fixture::new(vec![]);
    let mut client = start(&f, vec![Step::Say("It runs.")]).await;
    client.turn().await;
    let background = client.thread.background();
    background.stop(1).unwrap();
    while background.list()[0].end.is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(f.requests().len(), 2);
}

#[test]
fn only_a_session_with_a_user_goes_on_by_itself() {
    let f = Fixture::new(vec![]);
    let mut config = f.config();
    assert!(own_turns::are_possible(&config));
    config.approvals = Approvals::Decline;
    assert!(!own_turns::are_possible(&config));
    config.approvals = Approvals::Ask;
    config.parent = Some(Parent {
        id: "main".into(),
        shared: Weak::new(),
    });
    assert!(!own_turns::are_possible(&config));
}

#[test]
fn it_goes_on_only_so_often_without_the_user() {
    let mut turns = OwnTurns::default();
    assert!(!turns.take());
    turns.allow();
    assert_eq!((0..100).filter(|_| turns.take()).count(), 20);
    turns.allow();
    assert!(turns.take());
    turns.pause();
    assert!(!turns.take());
}

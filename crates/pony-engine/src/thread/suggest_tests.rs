use std::time::Duration;

use pony_protocol::{FollowUp, model::Role};
use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, write},
    *,
};

const ANSWER: &str =
    "NEXT: run the tests\nTASK: Fix b.txt | The word in b.txt is wrong. Correct it.";

fn start(f: &Fixture, change: impl FnOnce(&mut ThreadConfig)) -> Client {
    let mut config = f.config();
    config.suggestions = true;
    change(&mut config);
    Client::new(Thread::start(config).unwrap())
}

fn is_suggested(event: &Event) -> bool {
    matches!(event, Event::Suggested { .. })
}

async fn suggested(client: &mut Client) -> (Option<String>, Vec<FollowUp>) {
    match client.until(is_suggested).await.pop().unwrap() {
        Event::Suggested { next, tasks } => (next, tasks),
        _ => unreachable!(),
    }
}

/// Waits until this many requests were made.
async fn requests(f: &Fixture, count: usize) {
    while f.requests().len() < count {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn a_finished_turn_is_followed_by_suggestions() {
    let f = Fixture::new(vec![
        Step::Say("Done."),
        Step::Say(ANSWER),
        Step::Say("They pass."),
        Step::Say(ANSWER),
    ]);
    let mut client = start(&f, |_| {});
    client.say("look");
    client.turn().await;
    let (next, tasks) = suggested(&mut client).await;
    assert_eq!(next.as_deref(), Some("run the tests"));
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].title, "Fix b.txt");
    client.say("run the tests");
    client.turn().await;
    // The same work is not suggested again.
    assert_eq!(suggested(&mut client).await.1, []);

    let requests = f.requests();
    // It goes on from the conversation, which does not hear of it.
    assert_eq!(requests[1][..1], requests[0][..]);
    assert_eq!(requests[1][1].text(), "Done.");
    assert!(requests[1][2].role == Role::User && requests[1][2].text().contains("NEXT:"));
    assert_eq!(requests[2].len(), 3);
    assert_eq!(requests[2][2].text(), "run the tests");
    assert!(requests[3].last().unwrap().text().contains("- Fix b.txt"));
    // What it used counts, and a session that is opened later still has it.
    assert_eq!(client.thread.totals().usage.input, 4_000_000);
    let saved = f.config().store.read(client.thread.id()).unwrap();
    let saved = saved.events.iter().filter(|e| is_suggested(&e.event));
    assert_eq!(saved.count(), 2);
}

#[tokio::test]
async fn a_message_does_not_wait_for_suggestions() {
    let f = Fixture::new(vec![
        Step::Say("One."),
        Step::Hang("NEXT: "),
        Step::Say("Two."),
        Step::Hang("NEXT: "),
    ]);
    let mut client = start(&f, |config| {
        config.server.lane = Arc::new(crate::Lane::new(Some(1)));
    });
    client.say("one");
    client.turn().await;
    requests(&f, 2).await;
    client.say("two");
    let (_, events) = client.turn().await;
    assert!(!events.iter().any(is_suggested));
    assert_eq!(f.requests()[2].len(), 3);
    // Nor does the end of the session.
    requests(&f, 4).await;
    let closed = tokio::time::timeout(Duration::from_secs(5), client.thread.close());
    closed.await.unwrap();
}

#[tokio::test]
async fn suggestions_make_room_for_another_session() {
    let f = Fixture::new(vec![
        Step::Say("One."),
        Step::Hang("NEXT: "),
        Step::Say(ANSWER),
    ]);
    let lane = Arc::new(crate::Lane::new(Some(2)));
    let mut client = start(&f, |config| config.server.lane = lane.clone());
    client.say("one");
    client.turn().await;
    requests(&f, 2).await;
    let other = lane.enter("other", true, || {}).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(f.requests().len(), 2);
    drop(other);
    // It starts again once the other one is done.
    assert!(suggested(&mut client).await.0.is_some());
}

#[tokio::test]
async fn nothing_is_suggested_if_nobody_can_use_it() {
    // The script fails if there is one more request.
    let f = Fixture::new(vec![Step::Say("Done.")]);
    let mut client = start(&f, |config| config.approvals = Approvals::Decline);
    client.say("look");
    client.turn().await;

    let g = Fixture::new(vec![Step::Say("Done.")]);
    let mut limited = start(&g, |config| {
        config.cost_limits.session = Some(0.000_001);
    });
    limited.say("look");
    let approval = |event: &Event| matches!(event, Event::ApprovalRequested { .. });
    limited.turn().await;

    let h = Fixture::new(vec![
        Step::Call(vec![write("c.txt")]),
        Step::Call(vec![("glob", json!({"pattern": "*"}))]),
    ]);
    let mut stopped = start(&h, |_| {});
    stopped.say("write");
    stopped.until(approval).await;
    stopped.thread.send(Command::Interrupt);
    stopped.turn().await;

    tokio::time::sleep(Duration::from_millis(100)).await;
    for (f, count) in [(&f, 1), (&g, 1), (&h, 1)] {
        assert_eq!(f.requests().len(), count);
    }
}

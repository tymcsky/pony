use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, texts, write},
    *,
};

fn start(f: &Fixture, change: impl FnOnce(&mut ThreadConfig)) -> Client {
    let mut config = f.config();
    config.finish_check = true;
    change(&mut config);
    let client = Client::new(Thread::start(config).unwrap());
    client.thread.send(Command::SetMode {
        mode: Mode::AcceptEdits,
    });
    client
}

fn read(path: &str) -> Step {
    Step::Call(vec![("read_file", json!({ "path": path }))])
}

fn work() -> Vec<Step> {
    vec![
        read("a.txt"),
        read("b.txt"),
        Step::Call(vec![write("c.txt")]),
    ]
}

fn fixture(end: Vec<Step>) -> Fixture {
    let mut steps = work();
    steps.extend(end);
    Fixture::new(steps)
}

fn last(f: &Fixture, index: usize) -> String {
    texts(f.requests()[index].last().unwrap()).concat()
}

fn notices(events: &[Event]) -> String {
    let texts = events.iter().filter_map(|event| match event {
        Event::Notice { message, .. } => Some(message.as_str()),
        _ => None,
    });
    texts.collect::<Vec<_>>().join("\n")
}

#[tokio::test]
async fn what_is_open_goes_back_to_the_model() {
    let f = fixture(vec![
        Step::Say("All done."),
        Step::Say("OK: c.txt | it was written\nOPEN: Undo | nobody tried it"),
        read("c.txt"),
        Step::Say("Undo works now."),
        Step::Say("OPEN: Undo | there is still no code for it"),
        Step::Say("There is no undo."),
    ]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt, and make undo work");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    // It looks twice at most.
    assert_eq!(f.requests().len(), 9);
    // The check has the request and the work, but not the conversation.
    assert_eq!(f.requests()[4].len(), 1);
    let check = last(&f, 4);
    assert!(check.contains("make undo work") && check.contains("You called write_file"));
    assert!(check.contains("You: All done."), "{check}");
    assert!(!check.contains("already gone on once"));
    let note = last(&f, 5);
    assert!(note.contains("- Undo: nobody tried it") && !note.contains("c.txt"));
    assert!(last(&f, 7).contains("already gone on once"));
    assert!(last(&f, 8).contains("say plainly which of these points"));
    assert!(notices(&events).contains("- Undo: nobody tried it"));
}

#[tokio::test]
async fn a_result_that_is_fine_ends_the_turn() {
    let f = fixture(vec![Step::Say("Done."), Step::Say("OK: c.txt | written")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert_eq!(f.requests().len(), 5);
    assert_eq!(notices(&events), "");
    // Only the work on the next request counts for it.
    let mut steps = work();
    steps.extend([Step::Say("Again."), Step::Say("OK: c.txt | written")]);
    f.script.steps.lock().unwrap().extend(steps);
    client.say("Write it again");
    client.turn().await;
    let check = last(&f, 9);
    assert_eq!(check.matches("You called write_file").count(), 1, "{check}");
    assert!(check.contains("<request>\nWrite it again\n</request>"));
}

#[tokio::test]
async fn an_unclear_check_does_not_hold_up_the_turn() {
    let f = fixture(vec![Step::Say("Done."), Step::Say("Looks good!")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert!(notices(&events).contains("no clear answer"));

    let f = fixture(vec![Step::Say("Done."), Step::Refuse("no")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
}

#[tokio::test]
async fn a_check_can_be_stopped() {
    let f = fixture(vec![Step::Say("Done."), Step::Hang("OK")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    client
        .until(|event| matches!(event, Event::Activity { message } if message.starts_with("Comparing")))
        .await;
    client.thread.send(Command::Interrupt);
    assert_eq!(client.turn().await.0, TurnStatus::Interrupted);
}

#[tokio::test]
async fn small_things_and_questions_are_not_checked() {
    // Nothing changed.
    let f = Fixture::new(vec![
        read("a.txt"),
        read("b.txt"),
        read("a.txt"),
        Step::Say("One."),
    ]);
    let mut client = start(&f, |_| {});
    client.say("What is in there?");
    client.turn().await;
    assert_eq!(f.requests().len(), 4);

    let f = Fixture::new(vec![Step::Call(vec![write("c.txt")]), Step::Say("Done.")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    client.turn().await;
    assert_eq!(f.requests().len(), 2);

    let f = fixture(vec![Step::Say("Should it have more lines?")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    client.turn().await;
    assert_eq!(f.requests().len(), 4);

    // There is no request left to go on with.
    let f = fixture(vec![Step::Say("Done.")]);
    let mut client = start(&f, |config| config.max_requests = Some(5));
    client.say("Write c.txt");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert_eq!(f.requests().len(), 4);
}

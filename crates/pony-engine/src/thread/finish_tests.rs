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
async fn the_check_sees_what_changed_in_the_files() {
    let add = |text: &str| {
        Step::Call(vec![(
            "write_file",
            json!({ "path": "c.txt", "content": text }),
        )])
    };
    let mut steps = vec![read("a.txt"), add("first try\n"), read("c.txt")];
    steps.extend([
        add("second try\n"),
        Step::Say("Done."),
        Step::Say("OK: c.txt | it is there"),
    ]);
    let f = Fixture::new(steps);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let check = last(&f, 5);
    let changes = check.split_once("<changes>").unwrap().1;
    let (changes, work) = changes.split_once("</changes>").unwrap();
    assert!(
        changes.contains("+second try") && !changes.contains("first try"),
        "{check}"
    );
    assert!(
        work.contains("You called write_file {\"path\":\"c.txt\"}"),
        "{check}"
    );

    // Without copies of the files, the calls show what was written.
    let f = fixture(vec![Step::Say("Done."), Step::Say("OK: c.txt | written")]);
    let mut client = start(&f, |config| config.checkpoints = None);
    client.say("Write c.txt");
    client.turn().await;
    let check = last(&f, 4);
    assert!(
        !check.contains("<changes>") && check.contains("content"),
        "{check}"
    );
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

fn tasks(status: &str) -> Step {
    let tasks = json!([{"title": "Write it", "status": status}]);
    Step::Call(vec![("update_tasks", json!({ "tasks": tasks }))])
}

const KEEP_GOING: &str = "Improve this, and keep going until I say stop";
const GOES_ON: &str = "OK: c.txt | written\nGOES ON: keep going until I say stop";

#[tokio::test]
async fn work_goes_on_until_nothing_is_left() {
    let f = fixture(vec![
        Step::Say("Better."),
        Step::Say(GOES_ON),
        Step::Call(vec![write("d.txt")]),
        Step::Say("Even better."),
        Step::Say(GOES_ON),
        Step::Say("There is nothing left to improve."),
    ]);
    let mut client = start(&f, |_| {});
    client.say(KEEP_GOING);
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    // Nothing changed after the last time, so nobody asks again.
    assert_eq!(f.requests().len(), 9);
    assert!(last(&f, 5).contains("The person wrote: \"keep going until I say stop\""));
    let notices = notices(&events);
    assert_eq!(notices.matches("Going on, because you wrote").count(), 2);
    assert!(notices.contains("found nothing more to change"));
}

#[tokio::test]
async fn work_goes_on_if_the_check_misses_the_wish() {
    let f = Fixture::new(vec![
        tasks("in_progress"),
        read("a.txt"),
        Step::Call(vec![write("c.txt")]),
        tasks("done"),
        Step::Say("OK: c.txt | written"),
        Step::Say("There is nothing left to improve."),
    ]);
    let mut client = start(&f, |_| {});
    client.say("Work on this until I tell you to stop. Begin with c.txt");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let note = last(&f, 5);
    assert!(note.contains("The person wrote: \"Work on this until I tell you to stop\""));
    assert!(notices(&events).contains("Going on, because you wrote: Work on this"));
}

#[tokio::test]
async fn a_small_request_in_between_does_not_end_it() {
    let mut steps = work();
    steps.extend([
        Step::Hang(""),
        // The next request.
        read("a.txt"),
        Step::Say("It runs."),
        Step::Say(GOES_ON),
        Step::Say("There is nothing left to improve."),
    ]);
    let f = Fixture::new(steps);
    let mut client = start(&f, |_| {});
    client.say(KEEP_GOING);
    while f.requests().len() < 4 {
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    client.thread.send(Command::Interrupt);
    assert_eq!(client.turn().await.0, TurnStatus::Interrupted);
    client.say("Run it for me");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let check = last(&f, 6);
    assert!(check.contains("until I say stop\n[Here the person pressed stop.]"));
    // Nobody looked at the work before that, so it is there too.
    assert!(check.contains("You called write_file"), "{check}");
    assert!(last(&f, 7).contains("They have not ended that"));
}

#[tokio::test]
async fn words_that_the_person_did_not_write_do_not_count() {
    let f = fixture(vec![Step::Say("Done."), Step::Say(GOES_ON)]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert_eq!(f.requests().len(), 5);
}

#[tokio::test]
async fn a_finished_list_is_checked_before_the_answer() {
    let f = Fixture::new(vec![
        tasks("in_progress"),
        read("a.txt"),
        Step::Call(vec![write("c.txt")]),
        tasks("done"),
        Step::Say("OPEN: Undo | there is no code for it"),
        Step::Call(vec![write("d.txt")]),
        Step::Say("Undo is there too."),
        Step::Say("OPEN: Colours | they were not changed"),
        Step::Say("The colours are as before."),
        Step::Say("OPEN: Colours | they were not changed"),
        Step::Say("I did not change the colours."),
        // The next request.
        read("a.txt"),
        read("b.txt"),
        Step::Call(vec![write("e.txt")]),
        Step::Say("Done."),
        Step::Say("OK: all | seen"),
    ]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt, make undo work, and change the colours");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert!(last(&f, 4).contains("has just finished its task list"));
    let note = last(&f, 5);
    assert!(note.contains("- Undo: there is no code for it"));
    assert!(note.contains("the request is not"), "{note}");
    assert_eq!(f.requests().len(), 11);
    // What stayed open is known later, but is not what to do then.
    client.say("Write e.txt");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let check = last(&f, 15);
    assert!(check.contains("this was open. It counts only if"));
    assert!(check.contains("- Colours: they were not changed"));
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

#[tokio::test]
async fn an_offer_at_the_end_does_not_prevent_the_check() {
    let f = fixture(vec![
        Step::Say("It is there. Would you like to add a test for it?"),
        Step::Say("OPEN: Undo | nobody tried it"),
        Step::Say("There is no undo."),
        Step::Say("OK: Undo | the answer says that there is none"),
    ]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt, and make undo work");
    client.turn().await;
    assert!(last(&f, 5).contains("Undo"), "{}", last(&f, 5));

    // Here it has to know which one.
    let f = fixture(vec![Step::Say("It is there. Which undo do you mean?")]);
    let mut client = start(&f, |_| {});
    client.say("Write c.txt, and make undo work");
    client.turn().await;
    assert_eq!(f.requests().len(), 4);
}

#[tokio::test]
async fn the_rules_of_the_project_are_checked_too() {
    let f = fixture(vec![
        Step::Say("All done."),
        Step::Say("OK: c.txt | it was written"),
    ]);
    std::fs::write(f.root.join("AGENTS.md"), "Name each new file in LIST.md.").unwrap();
    let mut client = start(&f, |_| {});
    client.say("Write c.txt");
    client.turn().await;
    let check = last(&f, 4);
    assert!(
        check.contains("<rules>\nName each new file in LIST.md.\n</rules>"),
        "{check}"
    );
}

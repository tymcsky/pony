//! Models that get stuck in a loop, with a scripted model.

use serde_json::json;

use super::{
    rethinking::tests::circles,
    tests::{Client, Fixture, Step},
    *,
};

fn client(f: &Fixture) -> Client {
    // Git takes real time, which these tests do not have.
    let mut config = f.config();
    config.checkpoints = None;
    Client::new(Thread::start(config).unwrap())
}

const STOPPED: &str = "so your thinking was stopped";

fn last_text(messages: &[Message]) -> String {
    messages.last().unwrap().text()
}

#[tokio::test(start_paused = true)]
async fn a_model_that_goes_round_in_its_thoughts_is_told_to_decide() {
    let f = Fixture::new(vec![
        Step::Ponder(circles()),
        Step::Call(vec![("read_file", json!({"path": "a.txt"}))]),
        Step::Say("Done."),
    ]);
    let mut client = client(&f);
    client.say("go");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let told = |event: &Event| matches!(event, Event::Notice { message, .. } if message.contains("round in circles"));
    assert!(events.iter().any(told));
    let requests = f.requests();
    assert!(!last_text(&requests[0]).contains(STOPPED));
    assert!(last_text(&requests[1]).contains(STOPPED));
    // It is only for that one try.
    let texts = requests[2].iter().map(Message::text);
    assert!(!texts.collect::<String>().contains(STOPPED));
}

#[tokio::test(start_paused = true)]
async fn a_model_that_does_not_stop_going_round_ends_the_turn() {
    let f = Fixture::new((0..9).map(|_| Step::Ponder(circles())).collect());
    let mut client = client(&f);
    client.say("go");
    let (status, _) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { .. }));
    let requests = f.requests();
    assert_eq!(requests.len(), 3);
    // The note is there once, however often it was needed.
    assert_eq!(last_text(&requests[2]).matches(STOPPED).count(), 1);
}

#[tokio::test]
async fn a_garbled_call_is_thrown_away_once() {
    let garbled = || {
        let input = json!({"path": "a.txt", "async.a": 1, "async.b": 2, "title": "Hi"});
        Step::Call(vec![("read_file", input)])
    };
    let whole = Step::Call(vec![("read_file", json!({"path": "a.txt"}))]);
    let f = Fixture::new(vec![garbled(), whole, Step::Say("Done.")]);
    let mut client = client(&f);
    client.say("go");
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    // The model does not see what it wrote before.
    let requests = f.requests();
    assert_eq!(requests[0], requests[1]);
    assert!(!format!("{:?}", requests[2]).contains("async.a"));

    // The second time it is taken as it is.
    let f = Fixture::new(vec![garbled(), garbled(), Step::Say("Done.")]);
    let mut client = self::client(&f);
    client.say("go");
    client.turn().await;
    assert!(format!("{:?}", f.requests()[2]).contains("async.a"));
}

#[tokio::test]
async fn a_new_step_in_between_does_not_hide_a_loop() {
    let read = |path: &str| Step::Call(vec![("read_file", json!({"path": path}))]);
    let steps = (0..40).map(|n| match n % 3 {
        0 => Step::Call(vec![("glob", json!({"pattern": format!("*.{n}")}))]),
        1 => read("a.txt"),
        _ => read("b.txt"),
    });
    let mut steps: Vec<_> = steps.collect();
    // After the first time, the model gets a summary and one more chance.
    let first = 12;
    steps[first] = Step::Say("SUMMARY: a.txt and b.txt say nothing.");
    let f = Fixture::new(steps);
    let mut client = client(&f);
    client.say("go");
    let (status, events) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { .. }));
    let requests = f.requests();
    assert!(requests.len() < 25);
    let is_fresh = |event: &&Event| matches!(event, Event::Compacted { .. });
    assert_eq!(events.iter().filter(is_fresh).count(), 1);
    assert_eq!(requests[first + 1].len(), 1);
    let fresh = last_text(&requests[first + 1]);
    assert!(
        fresh.contains("SUMMARY: a.txt") && fresh.contains("took for granted"),
        "{fresh}"
    );
    assert!(
        fresh.contains("go") && !fresh.contains("<recent>"),
        "{fresh}"
    );
}

#[tokio::test]
async fn a_model_can_get_out_of_a_loop_with_a_summary() {
    let read = || Step::Call(vec![("read_file", json!({"path": "a.txt"}))]);
    let mut steps: Vec<_> = (0..7).map(|_| read()).collect();
    steps.extend([Step::Say("SUMMARY"), read(), Step::Say("Done.")]);
    let f = Fixture::new(steps);
    let mut client = client(&f);
    client.say("go");
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert_eq!(f.requests().len(), 10);
}

#[tokio::test(start_paused = true)]
async fn a_model_that_keeps_going_round_in_its_thoughts_starts_again_once() {
    let ruts = || (0..3).map(|_| Step::Ponder(circles()));
    let read = || Step::Call(vec![("read_file", json!({"path": "a.txt"}))]);
    let mut steps = vec![read()];
    steps.extend(ruts());
    steps.extend([Step::Say("SUMMARY"), read(), Step::Say("Done.")]);
    let f = Fixture::new(steps);
    let mut client = client(&f);
    client.say("go");
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let requests = f.requests();
    assert_eq!(requests.len(), 7);
    assert_eq!(requests[5].len(), 1);
    assert!(last_text(&requests[5]).contains("took for granted"));

    // The second time it ends, also if the model cannot even write the summary.
    let mut steps = vec![read()];
    steps.extend((0..20).map(|_| Step::Ponder(circles())));
    let f = Fixture::new(steps);
    let mut client = self::client(&f);
    client.say("go");
    let (status, events) = client.turn().await;
    assert!(matches!(status, TurnStatus::Failed { .. }));
    // Three tries of the step, of each summary, and of the step after it.
    assert_eq!(f.requests().len(), 13);
    let is_fresh = |event: &&Event| matches!(event, Event::Compacted { .. });
    assert_eq!(events.iter().filter(is_fresh).count(), 1);
}

#[tokio::test]
async fn a_model_that_only_writes_code_is_reminded_to_run_it() {
    let write = |n: u32| {
        let input = json!({"path": format!("part{n}.rs"), "content": "fn main() {}\n"});
        Step::Call(vec![("write_file", input)])
    };
    let mut steps: Vec<_> = (0..6).map(write).collect();
    steps.push(Step::Say("Done."));
    let f = Fixture::new(steps);
    let mut client = client(&f);
    client.thread.send(Command::SetMode {
        mode: Mode::AcceptEdits,
    });
    client.say("go");
    client.turn().await;
    let requests = f.requests();
    let reminder = "have not run anything since";
    assert!(!last_text(&requests[5]).contains(reminder));
    assert!(last_text(&requests[6]).contains(reminder));
}

#[tokio::test(start_paused = true)]
async fn a_plan_that_repeats_itself_is_no_answer() {
    let plan = format!(
        "{{\n  \"plan\",\n  \"update_tasks\",\n  \"tasks\",\n{}",
        "  \"plan\",\n".repeat(400)
    );
    let f = Fixture::new(vec![
        Step::Hang(plan.leak()),
        Step::Call(vec![("read_file", json!({"path": "a.txt"}))]),
        Step::Say("It says one."),
    ]);
    let mut client = client(&f);
    client.say("What is in a.txt?");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert_eq!(*f.script.had_to_call.lock().unwrap(), [false, true, false]);
}

#[tokio::test(start_paused = true)]
async fn calls_that_are_written_again_and_again_are_made_once() {
    let call = |path: &str| {
        format!(
            "<tool_call>{{\"name\": \"read_file\", \"arguments\": {{\"path\": \"{path}\"}}}}</tool_call>\n"
        )
    };
    let calls = [call("a.txt"), call("b.txt")].concat().repeat(20);
    let f = Fixture::new(vec![Step::Hang(calls.leak()), Step::Say("It says one.")]);
    let mut client = client(&f);
    client.say("What is in a.txt?");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    let made: Vec<_> = requests[1].iter().flat_map(Message::tool_uses).collect();
    assert_eq!(made.len(), 2);
    assert_eq!(made[0].input["path"], "a.txt");
}

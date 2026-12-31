//! The check of auto mode in the agent's own conversation.

use pony_protocol::Mode;
use serde_json::json;

use super::{
    tests::{Client, Fixture, Script, Step, results, write},
    *,
};

fn shell(command: &str) -> Step {
    Step::Call(vec![("shell", json!({"command": command}))])
}

/// A server that keeps one conversation ready, as most on the user's computer do.
fn on_small_server(steps: Vec<Step>) -> Fixture {
    let mut f = Fixture::new(vec![]);
    f.script = Arc::new(Script {
        steps: Mutex::new(steps.into()),
        slots: Some(1),
        ..Script::default()
    });
    f
}

fn start(mut config: ThreadConfig) -> Client {
    config.approvals = Approvals::Decline;
    config.gate.set_mode(Mode::Auto);
    Client::new(Thread::start(config).unwrap())
}

#[tokio::test]
async fn a_small_server_need_not_read_the_conversation_again_for_a_check() {
    let f = on_small_server(vec![
        shell("sort a.txt -o a.txt"),
        Step::Say("ALLOW"),
        shell("rm b.txt"),
        Step::Say("REFUSE: deletes b.txt"),
        Step::Say("Done."),
    ]);
    let mut client = start(f.config());
    client.say("sort the file");
    client.turn().await;
    assert!(f.root.join("b.txt").exists());
    let requests = f.requests();
    assert_eq!(requests.len(), 5);
    let offers = f.script.offers.lock().unwrap().clone();
    // The work goes on where the check began, with the same start and without the check.
    for (work, check, next) in [(0, 1, 2), (2, 3, 4)] {
        let (known, question) = requests[check].split_at(requests[check].len() - 1);
        assert_eq!(known[..known.len() - 1], requests[work][..]);
        assert_eq!(known, &requests[next][..known.len()]);
        assert_eq!(offers[check], offers[work]);
        assert_eq!(results(&question[0]).len(), 1);
        let text = question[0].text();
        assert!(text.starts_with("<note>\n") && text.ends_with("</note>"));
        assert!(text.contains("<person>\nsort the file\n</person>"));
    }
    assert!(requests[1][2].text().contains("sort a.txt -o a.txt"));
    let told = results(requests[4].last().unwrap())[0].1;
    assert!(told.starts_with("Deletes b.txt"), "{told}");
    let work = serde_json::to_string(&requests[4]).unwrap();
    assert!(!work.contains("safety check of Pony") && !work.contains("ALLOW"));
}

#[tokio::test]
async fn a_call_in_the_answer_of_the_check_does_not_run() {
    let f = on_small_server(vec![
        shell("rm b.txt"),
        Step::Call(vec![write("c.txt")]),
        Step::Call(vec![write("d.txt")]),
        Step::Say("Done."),
    ]);
    let mut client = start(f.config());
    client.say("tidy up");
    client.turn().await;
    let there = |name: &str| f.root.join(name).exists();
    assert!(there("b.txt") && !there("c.txt") && !there("d.txt"));
    let requests = f.requests();
    let told = results(requests[3].last().unwrap())[0].1;
    assert!(told.contains("gave no answer"), "{told}");
}

#[tokio::test]
async fn a_check_is_a_request_of_its_own_if_the_conversation_does_not_fit() {
    // Another model has not read it, and in the second case there is no room for the question.
    for (model, checker) in [("test", Some("other")), ("size-1000000", None)] {
        let f = on_small_server(vec![
            shell("sort a.txt -o a.txt"),
            Step::Say("ALLOW"),
            Step::Say("Done."),
            Step::Say("Done."),
        ]);
        let mut config = f.config();
        config.model = model.into();
        config.auto.model = checker.map(Into::into);
        let mut client = start(config);
        client.say("sort the file");
        client.turn().await;
        let check = &f.requests()[1];
        assert_eq!(check.len(), 1, "{model}");
        assert!(check[0].text().ends_with("ALLOW or REFUSE?"));
        assert_eq!(f.script.offers.lock().unwrap()[1].0, prompt::CHECK);
    }
}

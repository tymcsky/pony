//! The finish check by another model than the one that works, with scripted models.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Script, Step, write},
    *,
};

/// Works on a request that is big enough for the check, with this server for the advisor. The steps
/// are what the model of the session says after its work.
async fn work(cloud: Result<Server, String>, end: Vec<Step>) -> (Fixture, Vec<Event>) {
    let read = |path: &str| Step::Call(vec![("read_file", json!({ "path": path }))]);
    let mut steps = vec![read("a.txt"), read("b.txt")];
    steps.extend([Step::Call(vec![write("c.txt")]), Step::Say("Done.")]);
    steps.extend(end);
    let f = Fixture::new(steps);
    let own = ModelSettings {
        model: Some("strong".into()),
        ..ModelSettings::default()
    };
    let config = ThreadConfig {
        finish_check: true,
        advisor: Some("cloud".into()),
        models: [("cloud".into(), own)].into(),
        other_servers: [("cloud".into(), cloud)].into(),
        ..f.config()
    };
    let mut client = Client::new(Thread::start(config).unwrap());
    client.thread.send(Command::SetMode {
        mode: Mode::AcceptEdits,
    });
    client.say("Write c.txt, and make undo work");
    let (status, events) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    (f, events)
}

fn has_notice(events: &[Event], words: &str) -> bool {
    events
        .iter()
        .any(|event| matches!(event, Event::Notice { message, .. } if message.contains(words)))
}

#[tokio::test]
async fn the_advisor_checks_the_work_of_another_model() {
    let answers = [
        Step::Say("OPEN: Undo | nobody tried it"),
        Step::Say("OK: Undo | it was tried"),
    ];
    let cloud = Arc::new(Script {
        steps: Mutex::new(answers.into()),
        ..Script::default()
    });
    let server = Server {
        provider: cloud.clone(),
        lane: Arc::default(),
    };
    let (f, events) = work(Ok(server), vec![Step::Say("Undo works now.")]).await;
    // The model of the session only works, and hears what the advisor found.
    assert_eq!(f.requests().len(), 5);
    assert_eq!(cloud.requests.lock().unwrap().len(), 2);
    assert!(has_notice(&events, "- Undo: nobody tried it"));
}

#[tokio::test]
async fn the_model_of_the_session_checks_if_the_advisor_cannot() {
    let end = vec![Step::Say("OK: c.txt | it was written")];
    let (f, events) = work(Err("no key".into()), end).await;
    assert_eq!(f.requests().len(), 5);
    assert!(has_notice(&events, "cloud could not check the work"));
    assert!(!has_notice(&events, "could not compare"));
}

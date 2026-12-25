//! The finish check by another model than the one that works, with scripted models.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Script, Step, texts, write},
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

/// A project whose advisor gives these answers.
fn with_advisor(steps: Vec<Step>, answers: Vec<Step>) -> (Fixture, Arc<Script>, Client) {
    let f = Fixture::new(steps);
    let cloud = Arc::new(Script {
        steps: Mutex::new(answers.into()),
        ..Script::default()
    });
    let server = Server {
        provider: cloud.clone(),
        lane: Arc::default(),
    };
    let config = ThreadConfig {
        advisor: Some("cloud".into()),
        models: [("cloud".into(), ModelSettings::default())].into(),
        other_servers: [("cloud".into(), Ok(server))].into(),
        ..f.config()
    };
    let client = Client::new(Thread::start(config).unwrap());
    (f, cloud, client)
}

#[tokio::test]
async fn the_advisor_sees_the_plan_once_before_the_work_begins() {
    let list = |titles: &[&str]| {
        let task = |title| json!({"title": title, "status": "pending"});
        let tasks: Vec<_> = titles.iter().map(task).collect();
        Step::Call(vec![("update_tasks", json!({ "tasks": tasks }))])
    };
    let steps = vec![
        Step::Call(vec![("read_file", json!({"path": "a.txt"}))]),
        list(&["One thing"]),
        list(&["Parser", "Tests"]),
        list(&["Parser", "Tests", "More"]),
        Step::Say("What do you think?"),
    ];
    let (f, cloud, mut client) = with_advisor(steps, vec![Step::Say("Begin with a.txt.")]);
    client.say("Write a parser and its tests");
    client.turn().await;
    let asked = cloud.requests.lock().unwrap();
    assert_eq!(asked.len(), 1);
    let question = texts(asked[0].last().unwrap()).concat();
    assert!(
        question.contains("Write a parser and its tests")
            && question.contains("You called read_file")
    );
    let told = |index: usize| {
        let requests = f.requests();
        texts(requests[index].last().unwrap()).concat()
    };
    assert!(told(3).contains("Begin with a.txt."), "{}", told(3));
    assert!(!told(2).contains("stronger model") && !told(4).contains("stronger model"));
}

#[tokio::test]
async fn the_advisor_helps_a_model_that_goes_in_circles() {
    let read = || Step::Call(vec![("read_file", json!({"path": "a.txt"}))]);
    let mut steps: Vec<_> = (0..7).map(|_| read()).collect();
    steps.extend([Step::Say("SUMMARY"), Step::Say("Done.")]);
    let (f, cloud, mut client) = with_advisor(steps, vec![Step::Say("Look at b.txt instead.")]);
    client.say("go");
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    assert_eq!(cloud.requests.lock().unwrap().len(), 1);
    let requests = f.requests();
    let fresh: String = requests.last().unwrap().iter().flat_map(texts).collect();
    assert!(
        fresh.contains("SUMMARY") && fresh.contains("Look at b.txt instead."),
        "{fresh}"
    );
}

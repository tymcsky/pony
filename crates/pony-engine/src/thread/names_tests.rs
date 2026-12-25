//! Models that use the names of another agent's tools, with a scripted model.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Step},
    *,
};

#[tokio::test]
async fn a_call_with_the_names_of_another_agent_runs() {
    let f = Fixture::new(vec![
        Step::Call(vec![("Read", json!({"file_path": "a.txt"}))]),
        Step::Call(vec![("no_such_tool", json!({}))]),
        Step::Say("Done."),
    ]);
    std::fs::write(f.root.join("a.txt"), "the content\n").unwrap();
    let mut config = f.config();
    config.checkpoints = None;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("go");
    let (status, _) = client.turn().await;
    assert_eq!(status, TurnStatus::Completed);
    let requests = f.requests();
    let result = |at: usize| format!("{:?}", requests[at].last().unwrap().content);
    assert!(result(1).contains("the content"), "{}", result(1));
    assert!(result(2).contains("There is no tool named no_such_tool"));
}

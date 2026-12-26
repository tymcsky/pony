use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, texts},
    *,
};

/// The notes that a model gets that changed a file and then says that it is done.
async fn after_a_change(path: &str, finish_check: bool) -> Vec<String> {
    let edit = json!({"path": path, "content": "x = 1\n"});
    let f = Fixture::new(vec![
        Step::Call(vec![("write_file", edit)]),
        Step::Say("All done."),
        Step::Say("The tests cannot run here."),
    ]);
    std::fs::write(
        f.config().context.root.join("test_a.py"),
        "def test_a(): pass\n",
    )
    .unwrap();
    let mut config = f.config();
    config.finish_check = finish_check;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.thread.send(Command::SetMode {
        mode: Mode::AcceptEdits,
    });
    client.say("Set x to 1");
    client.turn().await;
    let requests = f.requests();
    let last = requests.iter().skip(2);
    last.map(|messages| texts(messages.last().unwrap()).concat())
        .collect()
}

#[tokio::test]
async fn a_change_of_code_is_not_done_before_the_tests_ran() {
    let notes = after_a_change("a.py", true).await;
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("python -m pytest"), "{}", notes[0]);
    assert!(after_a_change("a.md", true).await.is_empty());
    assert!(after_a_change("a.py", false).await.is_empty());
}

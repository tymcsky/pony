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
async fn a_file_with_a_mistake_is_not_done() {
    let write = |text: &str| {
        Step::Call(vec![(
            "write_file",
            json!({"path": "a.js", "content": text}),
        )])
    };
    let f = Fixture::new(vec![
        write("f(1;\n"),
        Step::Say("All done."),
        write("f(1;;\n"),
        Step::Say("It is right as it is."),
        Step::Say("It calls f."),
    ]);
    let mut config = f.config();
    config.finish_check = true;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.thread.send(Command::SetMode {
        mode: Mode::AcceptEdits,
    });
    client.say("Write a.js");
    client.turn().await;
    // It is said once, and not when the person only asks something.
    client.say("What does it do?");
    client.turn().await;
    let requests = f.requests();
    assert_eq!(requests.len(), 5);
    let last = |at: usize| texts(requests[at].last().unwrap()).concat();
    assert!(last(2).contains("not done yet"), "{}", last(2));
    assert!(last(2).contains("a.js:") && last(2).contains("syntax error"));
    assert!(
        !requests
            .iter()
            .skip(3)
            .any(|all| texts(all.last().unwrap()).concat().contains("not done yet"))
    );
}

#[tokio::test]
async fn code_that_was_only_copied_is_not_moved() {
    let code = "export function price(net) {\n  return net * 1.2;\n}\n";
    let move_it = json!({"names": ["price"], "from": "shop.js", "to": "price.js"});
    let f = Fixture::new(vec![
        Step::Call(vec![(
            "write_file",
            json!({"path": "price.js", "content": code}),
        )]),
        Step::Say("Moved."),
        Step::Call(vec![("move_code", move_it)]),
        Step::Say("Now it is moved."),
    ]);
    std::fs::write(f.root.join("shop.js"), code).unwrap();
    let mut config = f.config();
    config.finish_check = true;
    let mut client = Client::new(Thread::start(config).unwrap());
    client.thread.send(Command::SetMode {
        mode: Mode::AcceptEdits,
    });
    client.say("Move price to price.js");
    client.turn().await;
    let requests = f.requests();
    let last = |at: usize| texts(requests[at].last().unwrap()).concat();
    assert!(last(2).contains("twice now"), "{}", last(2));
    assert!(last(2).contains("price: in price.js, and still in shop.js"));
    assert!(
        !std::fs::read_to_string(f.root.join("shop.js"))
            .unwrap()
            .contains("price")
    );
}

#[tokio::test]
async fn a_change_of_code_is_not_done_before_the_tests_ran() {
    let notes = after_a_change("a.py", true).await;
    assert_eq!(notes.len(), 1);
    assert!(notes[0].contains("python -m pytest"), "{}", notes[0]);
    assert!(after_a_change("a.md", true).await.is_empty());
    assert!(after_a_change("a.py", false).await.is_empty());
}

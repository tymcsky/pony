use std::path::Path;

use pony_protocol::Mode;
use pony_tools::{Shell, paths};
use serde_json::json;

use super::{
    tests::{Client, Fixture, Step},
    *,
};
use crate::Rules;

async fn in_copy(f: &Fixture) -> ThreadConfig {
    let mut config = f.config();
    let home = paths::canonical(f.dir.path()).unwrap().join("home");
    std::fs::create_dir_all(&home).unwrap();
    let copy = ProjectCopy::open(&home, &f.root, "chat").await.unwrap();
    let root = copy.files.root.clone();
    let shell = Shell::detect();
    let gate = Gate::new(f.root.clone(), home.clone(), shell.kind, Rules::default());
    let gate = gate.in_copy(root.clone(), false);
    gate.set_mode(Mode::AcceptEdits);
    config.gate = Arc::new(gate);
    config.checkpoints = Checkpoints::new(&home, &root);
    config.context = ToolContext::new(root, shell, vec![]);
    config.copy = Some(Arc::new(copy));
    config
}

fn merged(event: &Event) -> bool {
    matches!(event, Event::CopyMerged { .. })
}

#[tokio::test]
async fn a_chat_changes_the_project_only_when_the_user_wants_it() {
    let write = |text| {
        let input = json!({"path": "a.txt", "content": text});
        Step::Call(vec![
            ("read_file", json!({"path": "a.txt"})),
            ("write_file", input),
        ])
    };
    let f = Fixture::new(vec![
        write("chat\n"),
        Step::Say("Done."),
        write("both\n"),
        Step::Say("Solved."),
    ]);
    let config = in_copy(&f).await;
    let root = config.context.root.clone();
    let mut client = Client::new(Thread::start(config).unwrap());
    let read = |folder: &Path| std::fs::read_to_string(folder.join("a.txt")).unwrap();
    client.say("write");
    client.turn().await;
    let first = f.requests()[0][0].text();
    assert!(first.contains(&format!("is a copy of {}", f.root.display())));
    assert_eq!((&*read(&root), &*read(&f.root)), ("chat\n", "one\n"));

    // The project changed in the same place, so the model puts both together first.
    std::fs::write(f.root.join("a.txt"), "person\n").unwrap();
    client.thread.send(Command::BringBack);
    let event = client.until(merged).await.pop().unwrap();
    assert!(matches!(event, Event::CopyMerged { files, conflicts: true } if files == ["a.txt"]));
    client.turn().await;
    assert_eq!(read(&f.root), "person\n");
    // One of the two must not disappear without a question.
    let asked = f.requests()[2].last().unwrap().text();
    assert!(asked.contains("Ask the person which one to keep"));
    client.thread.send(Command::BringBack);
    let event = client.until(merged).await.pop().unwrap();
    assert!(matches!(
        event,
        Event::CopyMerged {
            conflicts: false,
            ..
        }
    ));
    assert_eq!(read(&f.root), "both\n");

    // An undo would turn into a change of the project later.
    client.thread.send(Command::Undo {
        conversation: false,
    });
    let refused =
        |e: &Event| matches!(e, Event::Notice { message, .. } if message.contains("not kept"));
    client.until(refused).await;
    assert_eq!(read(&root), "both\n");
    let info = pony_store::info(&f.config().store.read(client.thread.id()).unwrap());
    assert_eq!((info.cwd, info.copy), (f.root.clone(), Some(root)));
}

#[tokio::test]
async fn a_chat_without_a_copy_has_nothing_to_bring() {
    let f = Fixture::new(vec![]);
    let mut client = Client::new(Thread::start(f.config()).unwrap());
    client.thread.send(Command::BringBack);
    let told = |e: &Event| matches!(e, Event::Notice { message, .. } if message.contains("itself"));
    client.until(told).await;
}

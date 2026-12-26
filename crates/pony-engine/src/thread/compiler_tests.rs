//! The compiler that runs beside the work, with a scripted model and a small crate.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, texts},
    *,
};

const REQUEST: &str = "Change one(), but do not run the tests";

fn write(path: &str, text: &str) -> Step {
    let input = json!({"path": path, "content": text});
    Step::Call(vec![("write_file", input)])
}

/// What the model was told last in each request, after changes of a crate in which `src/lib.rs` uses `src/a.rs`.
async fn told(mode: Mode, steps: Vec<Step>) -> (Fixture, Vec<String>) {
    let f = Fixture::new(steps);
    std::fs::create_dir(f.root.join("src")).unwrap();
    let put = |name: &str, text: &str| std::fs::write(f.root.join(name), text).unwrap();
    let package = "[package]\nname = \"small\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
    put("Cargo.toml", package);
    let user = "pub mod a;\n\npub fn two() -> u32 {\n    a::one() * 2\n}\n";
    put("src/lib.rs", user);
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(mode);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say(REQUEST);
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    let requests = f.requests();
    let last = requests
        .iter()
        .map(|all| texts(all.last().unwrap()).concat());
    let last = last.collect();
    (f, last)
}

#[tokio::test]
async fn an_error_in_a_file_that_the_model_did_not_open_goes_back_to_it() {
    let steps = vec![
        write("src/a.rs", "pub fn one() -> &'static str {\n    \"1\"\n}\n"),
        Step::Say("Done."),
        write("src/a.rs", "pub fn one() -> u32 {\n    1\n}\n"),
        Step::Say("Now it is done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ];
    let (_f, told) = told(Mode::Auto, steps).await;
    // It is there with the result if the compiler was that fast, and at the end in any case.
    let note = &told[2];
    assert!(note.contains("the compiler finds an error"), "{note}");
    assert!(note.contains("src/lib.rs:4: "), "{note}");
    assert!(note.contains("a::one() * 2"), "{note}");
    assert!(!told[4].contains("compiler finds"), "{}", told[4]);
}

#[tokio::test]
async fn nothing_runs_that_the_person_would_have_to_allow() {
    let steps = vec![
        write("src/a.rs", "pub fn one() -> &'static str {\n    \"1\"\n}\n"),
        Step::Say("Done."),
        Step::Say("They did not run."),
    ];
    let (f, told) = told(Mode::AcceptEdits, steps).await;
    assert!(!told.concat().contains("compiler finds"));
    assert!(!f.root.join("target").exists());
}

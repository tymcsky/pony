//! The tests of a project that Pony runs itself before the end, with a scripted model and shell.

use std::{collections::VecDeque, sync::Mutex};

use pony_protocol::model::ToolSpec;
use pony_tools::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput};
use serde_json::{Value, json};

use super::{
    tests::{Client, Fixture, Step, texts},
    *,
};

/// Takes the place of the shell.
#[derive(Clone)]
struct Shell {
    access: Access,
    /// What the commands bring, one after the other.
    results: Arc<Mutex<VecDeque<ToolOutput>>>,
}

impl Tool for Shell {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell".into(),
            description: "Runs a command".into(),
            input_schema: json!({"type": "object"}),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let title = input["command"].as_str().unwrap_or_default().to_owned();
        Ok(Prepared::new(self.access.clone(), title, self.clone()))
    }
}

#[async_trait::async_trait]
impl Action for Shell {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        let next = self.results.lock().unwrap().pop_front();
        next.expect("no further command was to run")
    }
}

fn write(text: &str) -> Step {
    let input = json!({"path": "a.py", "content": text});
    Step::Call(vec![("write_file", input)])
}

/// What the model was told last in each request.
async fn told(
    request: &str,
    access: Access,
    steps: Vec<Step>,
    results: Vec<ToolOutput>,
) -> Vec<String> {
    let f = Fixture::new(steps);
    std::fs::write(f.root.join("test_a.py"), "def test_a(): pass\n").unwrap();
    let results = Arc::new(Mutex::new(VecDeque::from(results)));
    let mut config = f.config();
    config.finish_check = true;
    config.tools.retain(|tool| tool.spec().name != "shell");
    config.tools.push(Arc::new(Shell {
        access,
        results: results.clone(),
    }));
    config.gate.set_mode(Mode::AcceptEdits);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say(request);
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    assert!(results.lock().unwrap().is_empty());
    let requests = f.requests();
    let last = requests
        .iter()
        .map(|all| texts(all.last().unwrap()).concat());
    last.collect()
}

#[tokio::test]
async fn tests_that_pass_need_no_further_word() {
    let steps = vec![write("x = 1\n"), Step::Say("Done.")];
    let results = vec![ToolOutput::ok("1 passed")];
    let told = told("Set x", Access::Nothing, steps, results).await;
    assert_eq!(told.len(), 2);
}

#[tokio::test]
async fn failing_tests_go_back_to_the_model_until_they_pass() {
    let steps = vec![
        write("x = 1\n"),
        Step::Say("Done."),
        write("x = 2\n"),
        Step::Say("Now it is done."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ];
    let results = vec![ToolOutput::error("x is 1"), ToolOutput::ok("1 passed")];
    let told = told("Set x", Access::Nothing, steps, results).await;
    assert_eq!(told.len(), 5);
    let note = &told[2];
    assert!(note.contains("Pony ran them: python -m pytest"), "{note}");
    assert!(note.contains("did not pass:\n\nx is 1"), "{note}");
}

#[tokio::test]
async fn tests_that_go_on_are_no_proof() {
    let steps = vec![
        write("x = 1\n"),
        Step::Say("Done."),
        Step::Say("They still run."),
    ];
    let text = format!("[It {} 1.]", pony_tools::GOES_ON);
    let told = told("Set x", Access::Nothing, steps, vec![ToolOutput::ok(text)]).await;
    assert!(told[2].contains("not done yet"), "{}", told[2]);
}

#[tokio::test]
async fn the_model_is_asked_if_the_person_has_a_say() {
    let ask = Access::Shell("python -m pytest".into());
    for (request, access) in [
        ("Set x, but do not run the tests", Access::Nothing),
        ("Set x", ask),
    ] {
        let steps = vec![
            write("x = 1\n"),
            Step::Say("Done."),
            Step::Say("They did not run."),
        ];
        let told = told(request, access, steps, vec![]).await;
        assert!(told[2].contains("Run them now"), "{}", told[2]);
    }
}

#[tokio::test]
async fn a_request_about_failing_tests_begins_with_them() {
    let steps = vec![Step::Say("It fails because the test is wrong.")];
    let results = vec![ToolOutput::error("test_a: 1 is not 2")];
    let told = told("Why do the tests fail?", Access::Nothing, steps, results).await;
    assert_eq!(told, ["test_a: 1 is not 2"]);
}

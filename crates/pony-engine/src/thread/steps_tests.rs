//! Tests that fail are run step by step, with a scripted model and the real shell.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, texts},
    *,
};

const TESTS: &str = "import test from 'node:test';\nimport { price } from './code.mjs';\n\
                     import assert from 'node:assert';\n\
                     test('has tax', () => assert.equal(price(200), 240));\n";

fn code(tax: &str) -> String {
    format!("const TAX = {tax};\nexport function price(net) {{\n  return net * TAX;\n}}\n")
}

/// What the model hears after its tests, before and after it changed the code.
async fn told(changed: String) -> [String; 2] {
    let write = json!({"path": "code.mjs", "content": changed});
    let run = || Step::Call(vec![("shell", json!({"command": "node --test"}))]);
    let f = Fixture::new(vec![
        Step::Call(vec![("read_file", json!({"path": "code.mjs"}))]),
        run(),
        // The check of auto mode.
        Step::Say("ALLOW"),
        Step::Call(vec![("write_file", write)]),
        run(),
        Step::Say("It is still wrong."),
        Step::Say("One test still fails."),
        // The check of the work.
        Step::Say("Nothing is open."),
    ]);
    std::fs::write(f.root.join("code.mjs"), code("0.2")).unwrap();
    std::fs::write(f.root.join("code.test.mjs"), TESTS).unwrap();
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Change the code");
    client.turn().await;
    let requests = f.requests();
    let told = |request: usize| texts(requests[request].last().unwrap()).concat();
    [told(3), told(5)]
}

#[tokio::test]
async fn a_test_that_fails_shows_the_values_of_its_code() {
    let [first, second] = told(code("0.12")).await;
    assert!(first.contains("-> net = 200, TAX = 0.2\n"), "{first}");
    assert!(second.contains("-> net = 200, TAX = 0.12"), "{second}");
    assert!(!second.contains("exactly the same way"), "{second}");
}

#[tokio::test]
async fn a_change_that_did_not_help_is_known_to_have_run() {
    let [_, second] = told(code("0.1 + 0.1")).await;
    assert!(second.contains("the new code ran"), "{second}");
}

#[tokio::test]
async fn tests_that_pony_runs_first_show_them_at_once() {
    let f = Fixture::new(vec![
        // The check of auto mode.
        Step::Say("ALLOW"),
        Step::Say("The test fails because TAX is wrong."),
    ]);
    std::fs::write(f.root.join("code.mjs"), code("0.2")).unwrap();
    std::fs::write(f.root.join("code.test.mjs"), TESTS).unwrap();
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Run `node --test`. Why do the tests fail?");
    client.turn().await;
    let told = texts(f.requests()[1].last().unwrap()).concat();
    assert!(told.contains("-> net = 200, TAX = 0.2\n"), "{told}");
}

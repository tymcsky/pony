//! Tests that failed before the request too, with a scripted model and the real shell.

use serde_json::json;

use super::{
    tests::{Client, Fixture, Step, texts},
    *,
};

const TESTS: &str = "import test from 'node:test';\nimport { one, two } from './code.mjs';\n\
                     import assert from 'node:assert';\n\
                     test('one is right', () => assert.equal(one, 1));\n\
                     test('two is right', () => assert.equal(two, 2));\n";

/// What the model hears after its tests, if the code was `before` and becomes `after`.
async fn told(before: &str, after: &str) -> String {
    let write = json!({"path": "code.mjs", "content": after});
    let f = Fixture::new(vec![
        Step::Call(vec![("read_file", json!({"path": "code.mjs"}))]),
        Step::Call(vec![("write_file", write)]),
        Step::Call(vec![("shell", json!({"command": "node --test"}))]),
        // The check of auto mode.
        Step::Say("ALLOW"),
        Step::Say("One test fails."),
        // Work with several steps is compared with the request.
        Step::Say("Nothing is open."),
    ]);
    std::fs::write(f.root.join("code.mjs"), before).unwrap();
    std::fs::write(f.root.join("code.test.mjs"), TESTS).unwrap();
    let mut config = f.config();
    config.finish_check = true;
    config.gate.set_mode(Mode::Auto);
    let mut client = Client::new(Thread::start(config).unwrap());
    client.say("Change the code");
    assert_eq!(client.turn().await.0, TurnStatus::Completed);
    texts(f.requests()[4].last().unwrap()).concat()
}

#[tokio::test]
async fn the_model_hears_which_tests_failed_before_its_work() {
    let right = "export const one = 1, two = 2;\n";
    let (one_wrong, both_wrong) = (
        "export const one = 0, two = 2;\n",
        "export const one = 0, two = 0;\n",
    );
    let (new, old, both) = tokio::join!(
        told(right, one_wrong),
        told(one_wrong, "export const one = 3, two = 2;\n"),
        told(one_wrong, both_wrong),
    );
    assert!(new.contains("None of them failed there"), "{new}");
    assert!(
        old.contains("not the reason:\n- one is right\nLeave them"),
        "{old}"
    );
    assert!(
        both.contains("- one is right\nThese did not, so correct them:\n- two is right"),
        "{both}"
    );
}

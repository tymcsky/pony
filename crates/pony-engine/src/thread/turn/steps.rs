//! Shows a model what its code really does, if its tests still fail after it changed something. The first time,
//! most models find the mistake by reading.

use std::time::Duration;

use pony_protocol::Event;
use pony_tools::follow_steps;
use tokio_util::sync::CancellationToken;

use super::{
    super::steer::{
        Done,
        tests_run::{changed_code, only_tests},
    },
    Worker,
};

/// The person may wait for this, so it is only for quick tests.
const MAX_TIME: Duration = Duration::from_secs(30);

#[derive(Default)]
pub struct Steps {
    /// Whether the tests failed since the last time that they passed.
    has_failed: bool,
    /// Whether the code changed after that.
    has_changed: bool,
    /// Tests that failed again after a change, and what they printed.
    failed_again: Option<(String, String)>,
}

impl Steps {
    /// Follows a call that ran or failed.
    pub fn follow(&mut self, call: &Done) {
        self.has_changed |= changed_code(call).is_some();
        let command = call.input["command"].as_str().unwrap_or_default().trim();
        if call.name != "shell" || !only_tests(command) {
            return;
        }
        let is_again = self.has_failed && self.has_changed && call.failed;
        self.failed_again = is_again.then(|| (command.to_owned(), call.text.to_owned()));
        self.has_failed = call.failed;
        self.has_changed = false;
    }
}

impl Worker {
    /// What Pony knows about tests that just failed, and their output does not say.
    pub(super) async fn about_failed_tests(
        &mut self,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let before = self.compare_with_before(cancel).await;
        let steps = self.show_steps(cancel).await;
        let known: Vec<String> = before.into_iter().chain(steps).collect();
        (!known.is_empty()).then(|| known.join("\n\n"))
    }

    /// The lines that ran in a test that failed again, with their values.
    async fn show_steps(&mut self, cancel: &CancellationToken) -> Option<String> {
        let (command, output) = self.steps.failed_again.take()?;
        if !self.can_test() || !self.may_run_aside(&command, cancel).await {
            return None;
        }
        let message = "Running the failed test step by step".to_owned();
        self.shared.hub.emit(Event::Activity { message });
        let context = &self.config.context;
        follow_steps(context, &command, &output, MAX_TIME, cancel.child_token()).await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn only_a_failure_after_a_change_is_followed() {
        let mut steps = Steps::default();
        let tests = json!({"command": "node --test"});
        let edit = json!({"path": "a.js"});
        let done = |name, input, failed| Done {
            name,
            input,
            text: "",
            image: None,
            failed,
        };
        let mut run = |failed| {
            steps.follow(&done("shell", &tests, failed));
            steps.failed_again.take().is_some()
        };
        assert!(!run(true));
        assert!(!run(true));
        for (failed, is_followed) in [(true, true), (true, true), (false, false), (true, false)] {
            steps.follow(&done("edit_file", &edit, false));
            steps.follow(&done("shell", &tests, failed));
            assert_eq!(steps.failed_again.take().is_some(), is_followed);
        }
    }
}

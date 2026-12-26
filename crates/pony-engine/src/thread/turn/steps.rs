//! Shows a model what the code really does if tests fail. A small model works that out in its head, for minutes
//! and wrongly.

use std::{path::Path, time::Duration};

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
    /// Whether the model saw the steps of the code as it is now.
    are_known: bool,
    /// The code that changed last.
    changed: Option<String>,
    /// Tests that just failed, and what they printed.
    failed: Option<(String, String)>,
}

impl Steps {
    /// Follows a call that ran or failed.
    pub fn follow(&mut self, call: &Done) {
        if let Some(path) = changed_code(call) {
            self.are_known = false;
            self.changed = Some(path);
        }
        let command = call.input["command"].as_str().unwrap_or_default().trim();
        if call.name != "shell" || !only_tests(command) {
            return;
        }
        let is_new = call.failed && !self.are_known;
        self.failed = is_new.then(|| (command.to_owned(), call.text.to_owned()));
        self.are_known |= call.failed;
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
        if let (Some(steps), Some(changed)) = (&steps, &self.steps.changed)
            && ran(changed, steps)
        {
            self.steer.checks.used_change();
        }
        let known: Vec<String> = before.into_iter().chain(steps).collect();
        (!known.is_empty()).then(|| known.join("\n\n"))
    }

    /// The lines that ran in the tests that failed, with their values.
    async fn show_steps(&mut self, cancel: &CancellationToken) -> Option<String> {
        let (command, output) = self.steps.failed.take()?;
        if !self.config.finish_check
            || !self.can_test()
            || !self.may_run_aside(&command, cancel).await
        {
            return None;
        }
        let message = "Running the failed tests step by step".to_owned();
        self.shared.hub.emit(Event::Activity { message });
        let context = &self.config.context;
        follow_steps(context, &command, &output, MAX_TIME, cancel.child_token()).await
    }
}

/// Whether a file is among those of the steps, each of which stands in a line of its own.
fn ran(path: &str, steps: &str) -> bool {
    let mut lines = steps.lines().filter(|line| !line.is_empty());
    lines.any(|line| Path::new(path).ends_with(line))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_file_is_found_among_the_steps() {
        let steps = "These lines ran:\n\na.test.js:3: f()\nsrc/a.js\n1: x  -> x = 1";
        assert!(ran("src/a.js", steps) && ran("/p/src/a.js", steps));
        assert!(!ran("src/b.js", steps) && !ran("a.test.js", steps));
    }

    #[test]
    fn code_that_did_not_change_is_followed_once() {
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
            steps.failed.take().is_some()
        };
        assert!(run(true));
        assert!(!run(true));
        for failed in [true, false, true] {
            steps.follow(&done("edit_file", &edit, false));
            steps.follow(&done("shell", &tests, failed));
            assert_eq!(steps.failed.take().is_some(), failed);
        }
    }
}

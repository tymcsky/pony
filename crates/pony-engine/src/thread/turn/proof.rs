//! Sends a model back that wants to end without a run of the tests.

use super::{super::question::asks_person, Worker};

impl Worker {
    /// What to tell the model if the tests did not run since the last change, or failed.
    pub fn untested(&mut self, answer: &str) -> Option<String> {
        // Agents have only their part, and others may be in the middle of theirs.
        let can_run = self.tools.contains_key("shell") && self.config.parent.is_none();
        if !self.config.finish_check || !can_run || asks_person(answer) {
            return None;
        }
        let root = &self.config.context.root;
        self.steer.tests_run.note(answer, root)
    }
}

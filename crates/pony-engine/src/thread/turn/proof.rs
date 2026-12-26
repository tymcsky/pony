//! Sends a model back that wants to end with a broken file, or without a run of the tests.

use super::{super::question::asks_person, Worker};

impl Worker {
    /// What to tell a model that wants to end with this answer, if something shows that the work is not done.
    pub fn unproven(&mut self, answer: &str) -> Option<String> {
        if !self.config.finish_check || asks_person(answer) {
            return None;
        }
        self.mistakes()
            .or_else(|| self.copies())
            .or_else(|| self.untested(answer))
    }

    /// A small model that did not understand such a note after its edit goes on, and says that all is done.
    fn mistakes(&mut self) -> Option<String> {
        // A question about the work is not a wish to go on with it.
        if self.steer.asked_about_mistakes || !self.steer.has_acted() {
            return None;
        }
        let open = self.config.context.mistakes()?;
        self.steer.asked_about_mistakes = true;
        Some(format!(
            "The work is not done yet, because this is still wrong:\n\n{open}\nCorrect it, and then answer the \
             person again. If it is right as it is, only say why."
        ))
    }

    /// A model that moves code by hand often forgets to take it out of the old file.
    fn copies(&mut self) -> Option<String> {
        if self.steer.asked_about_copies || !self.steer.has_acted() {
            return None;
        }
        let left = self.config.context.copies()?;
        self.steer.asked_about_copies = true;
        Some(format!(
            "This code is in the project twice now:\n\n{left}\n\nIf the request was to move or to split it, do \
             that now, and then answer the person again. If both files need their own, only say so."
        ))
    }

    /// Names the one step that is surely left, for a model that must make a call now but may see none.
    pub fn last_step(&self) -> Option<String> {
        let is_meant = self.steer.must_call && self.config.finish_check && self.can_test();
        let root = &self.config.context.root;
        let step = is_meant.then(|| self.steer.tests_run.last_step(root))??;
        Some(format!(" {step}"))
    }

    /// Agents have only their part, and others may be in the middle of theirs.
    fn can_test(&self) -> bool {
        self.tools.contains_key("shell") && self.config.parent.is_none()
    }

    fn untested(&mut self, answer: &str) -> Option<String> {
        if !self.can_test() {
            return None;
        }
        let root = &self.config.context.root;
        self.steer.tests_run.note(answer, root)
    }
}

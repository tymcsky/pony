//! Sends a model back that wants to end with a broken file, or without a run of the tests. If it can, Pony runs
//! them itself.

use pony_protocol::{
    Mode, ToolStatus,
    model::{Block, Message, Role},
    new_id,
};
use pony_tools::GOES_ON;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{
    super::{
        question::asks_person,
        steer::{Course, tests_run},
    },
    Call, Worker,
};
use crate::permissions::Verdict;

/// What a person writes who does not want a run of the tests. The model then decides what is meant.
const NO_TESTS: [&str; 6] = [
    "not run",
    "n't run",
    "without running",
    "not test",
    "n't test",
    "no test",
];

impl Worker {
    /// What to tell a model that wants to end with this answer, if something shows that the work is not done.
    pub async fn unproven(&mut self, answer: &str, cancel: &CancellationToken) -> Option<String> {
        if !self.config.finish_check || asks_person(answer) {
            return None;
        }
        if let Some(note) = self
            .mistakes()
            .or_else(|| self.copies())
            .or_else(|| self.not_made())
        {
            return Some(note);
        }
        if let Some(note) = self.compiler_errors(cancel).await {
            return Some(note);
        }
        if let Some(note) = self.wrong_examples(cancel).await {
            return Some(note);
        }
        match self.failing_tests(cancel).await {
            None => self.untested(answer),
            note => note,
        }
    }

    /// Runs the tests of the project if the model did not, and says what is wrong with them. Tests that pass
    /// need no further word from the model.
    async fn failing_tests(&mut self, cancel: &CancellationToken) -> Option<String> {
        if !self.can_test() || self.wants_no_tests() {
            return None;
        }
        let command = self
            .steer
            .tests_run
            .take_command(&self.config.context.root)
            .filter(|command| self.runs_without_asking(command))?;
        let calls = [Call {
            id: new_id(),
            name: "shell".into(),
            input: json!({ "command": command }),
        }];
        let (mut results, statuses) = self.run_calls(&calls, cancel).await;
        let Some(Block::ToolResult { text, .. }) = results.first() else {
            return None;
        };
        let text = text.clone();
        let advice = match self.steer(&calls, &mut results, &statuses) {
            Course::Note(note) => format!("{note}\n\n"),
            // This is no step of the model, so it cannot be the one that shows that it is stuck.
            Course::Fine | Course::Stuck => String::new(),
        };
        let what = match statuses.first()? {
            ToolStatus::Succeeded if text.contains(GOES_ON) => "They are not done yet",
            ToolStatus::Failed => "They did not pass",
            _ => return None,
        };
        let more = self.about_failed_tests(cancel).await;
        let more = more.map_or_else(String::new, |more| format!("{more}\n\n"));
        Some(format!(
            "You changed code, but the tests of the project did not run since, so Pony ran them: {command}\n\
             {what}:\n\n{text}\n\n{more}{advice}If your change is the reason, or the person asked for passing tests, correct \
             it now. Pony then runs them again. Otherwise tell the person which tests fail and why."
        ))
    }

    fn wants_no_tests(&self) -> bool {
        let request = self.steer.request_text() + &self.steer.before();
        let request = request.to_lowercase();
        NO_TESTS.iter().any(|words| request.contains(words))
    }

    /// Runs the tests first if the request is about tests that fail, as if the model had called for it.
    pub(super) async fn begin_with_tests(
        &mut self,
        cancel: &CancellationToken,
    ) -> Result<Option<Vec<Block>>, String> {
        let begins = std::mem::take(&mut self.steer.begins);
        if !begins || !self.can_test() || self.wants_no_tests() {
            return Ok(None);
        }
        let Some(command) =
            tests_run::asked::command(&self.steer.request_text(), &self.config.context.root)
                .filter(|command| self.runs_without_asking(command))
        else {
            return Ok(None);
        };
        let call = Block::ToolUse {
            id: new_id(),
            name: "shell".into(),
            input: json!({ "command": command }),
        };
        let message = Message {
            role: Role::Assistant,
            content: vec![call],
            raw: None,
        };
        let calls: Vec<Call> = message
            .tool_uses()
            .map(|call| self.understand(call))
            .collect();
        self.push(message)?;
        let (mut results, statuses) = self.run_calls(&calls, cancel).await;
        // The first step cannot be one too many.
        let _ = self.steer(&calls, &mut results, &statuses);
        let more = self.about_failed_tests(cancel).await;
        self.notes.extend(more);
        Ok(Some(results))
    }

    /// Whether nobody has to be asked. What the person would have to allow is for the model to ask for.
    pub(super) fn runs_without_asking(&self, command: &str) -> bool {
        let gate = &self.shared.gate;
        let input = json!({ "command": command });
        let tool = self.tools.get("shell");
        let prepared = tool.and_then(|tool| tool.prepare(input, &self.config.context).ok());
        prepared.is_some_and(|prepared| {
            gate.mode() == Mode::Auto || matches!(gate.check(&prepared.access), Verdict::Allow)
        })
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

    /// A small model that split its work into files often forgets the last one.
    fn not_made(&mut self) -> Option<String> {
        if !self.steer.has_acted() {
            return None;
        }
        let names = std::mem::take(&mut self.steer.not_there).join(" ");
        let left = pony_tools::named_files(&self.config.context.root, &names).missing;
        (!left.is_empty()).then(|| {
            format!(
                "The person named {}, and there is still no such file. If the request was to make it, do that \
                 now, and then answer the person again. If not, only say why it is not there.",
                left.join(" and ")
            )
        })
    }

    /// Names the one step that is surely left, for a model that must make a call now but may see none.
    pub fn last_step(&self) -> Option<String> {
        let is_meant = self.steer.must_call && self.config.finish_check && self.can_test();
        let root = &self.config.context.root;
        let step = is_meant.then(|| self.steer.tests_run.last_step(root))??;
        Some(format!(" {step}"))
    }

    /// Agents have only their part, and others may be in the middle of theirs.
    pub(super) fn can_test(&self) -> bool {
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

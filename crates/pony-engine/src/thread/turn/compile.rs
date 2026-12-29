//! Runs the compiler of the project beside the work of the model.

use pony_protocol::{Event, NoticeLevel};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{Call, Worker};
use crate::{
    hooks::HookEvent,
    thread::compiler::{self, MAX_TIME},
};

impl Worker {
    /// Keeps the compiler from holding files that a command of the model needs.
    pub(super) fn make_way(&mut self, calls: &[Call]) {
        if calls.iter().any(|call| call.name == "shell") {
            self.compiler.pause();
        }
    }

    /// Starts the compiler if code changed. The model does not wait for it.
    pub(super) async fn compile(&mut self, cancel: &CancellationToken) {
        let Some(file) = self.compiler.due() else {
            return;
        };
        // The compiler would only say again what the model already knows.
        if self.config.context.mistakes().is_some() {
            return;
        }
        let context = &self.config.context;
        let command = (self.config.finish_check && self.can_test())
            .then_some(file)
            .and_then(|file| compiler::find(&context.root, file));
        let Some(command) = command else {
            return self.compiler.skip();
        };
        if !self.may_run_aside(&command, cancel).await {
            return self.compiler.skip();
        }
        let stop = CancellationToken::new();
        match pony_tools::run_aside(context, &command, None, MAX_TIME, stop.clone()).await {
            Ok(output) => self.compiler.follow(output, &context.root, stop),
            // The model hears the same reason with its next command.
            Err(_) => self.compiler.skip(),
        }
    }

    /// Whether Pony may run a command that the model did not call for. A hook of the person can object too.
    pub(super) async fn may_run_aside(&self, command: &str, cancel: &CancellationToken) -> bool {
        if !self.runs_without_asking(command) {
            return false;
        }
        let input = json!({ "title": command, "input": { "command": command } });
        let checked = self.hooks(HookEvent::BeforeTool, Some("shell"), input, cancel);
        checked.await.objection.is_none()
    }

    /// Errors that the compiler found in the meantime, for the model.
    pub(super) fn compiler_news(&mut self) -> Option<String> {
        let (found, text) = self.compiler.take_news()?;
        let errors = if found == 1 { "error" } else { "errors" };
        let message = format!("The compiler finds {found} new {errors} after the last change.");
        self.shared.hub.notice(NoticeLevel::Info, message);
        Some(text)
    }

    /// What to tell a model that wants to end with code that does not compile.
    pub(super) async fn compiler_errors(&mut self, cancel: &CancellationToken) -> Option<String> {
        if !self.steer.has_acted() {
            return None;
        }
        self.compile(cancel).await;
        if self.compiler.is_running() {
            let message = "Compiling to check the changes".to_owned();
            self.shared.hub.emit(Event::Activity { message });
            tokio::select! {
                biased;
                () = cancel.cancelled() => return None,
                () = self.compiler.wait() => {}
            }
        }
        self.compiler.take_left()
    }
}

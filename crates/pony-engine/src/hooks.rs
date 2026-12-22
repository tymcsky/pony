//! Commands of the user that run when something happens.
//!
//! A hook gets a JSON object as its input. If it ends with exit code 2, it objects, and what it
//! wrote to its error output says why. Any other failure is only reported.

use std::{sync::Arc, time::Duration};

use pony_tools::{ToolContext, run_script};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use crate::permissions::wildcard;

const DEFAULT_TIMEOUT: u64 = 60;
/// The exit code with which a hook objects.
const OBJECTS: i32 = 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum HookEvent {
    /// Before the first message of a session. The model sees the output.
    SessionStart,
    /// Before a message goes to the model, which sees the output too. An objection holds it back.
    BeforePrompt,
    /// Before a tool call. An objection prevents it.
    BeforeTool,
    /// After a tool call. The model sees an objection.
    AfterTool,
    /// When Pony waits for the user to approve a call.
    NeedsApproval,
    /// When the model is done. After an objection it goes on.
    TurnEnd,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Hook {
    pub event: HookEvent,
    /// For the events about tools: only these, in which `*` stands for any characters.
    #[serde(default)]
    pub tools: Vec<String>,
    pub command: String,
    pub timeout_seconds: Option<u64>,
}

impl Hook {
    fn matches(&self, event: HookEvent, tool: Option<&str>) -> bool {
        let named = |tool| self.tools.iter().any(|pattern| wildcard(pattern, tool));
        self.event == event && (self.tools.is_empty() || tool.is_some_and(named))
    }
}

/// What the hooks of one event said.
#[derive(Debug, Default)]
pub struct Outcome {
    /// What they wrote, for the model.
    pub output: Vec<String>,
    /// Why one of them objects. The hooks after it did not run.
    pub objection: Option<String>,
    /// What went wrong, for the user.
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Hooks(pub Arc<[Hook]>);

impl Hooks {
    /// The ones that also count for sub-agents: those about tools. The others are about the
    /// conversation with the user.
    pub fn for_agents(&self) -> Self {
        let about_tools = |hook: &&Hook| {
            matches!(
                hook.event,
                HookEvent::BeforeTool | HookEvent::AfterTool | HookEvent::NeedsApproval
            )
        };
        Hooks(self.0.iter().filter(about_tools).cloned().collect())
    }

    pub fn has(&self, event: HookEvent, tool: Option<&str>) -> bool {
        self.0.iter().any(|hook| hook.matches(event, tool))
    }

    pub async fn run(
        &self,
        event: HookEvent,
        tool: Option<&str>,
        input: &Value,
        context: &ToolContext,
        cancel: &CancellationToken,
    ) -> Outcome {
        let mut outcome = Outcome::default();
        for hook in self.0.iter().filter(|hook| hook.matches(event, tool)) {
            let seconds = hook.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT).max(1);
            let limit = Duration::from_secs(seconds);
            let input = format!("{input}\n");
            let end = run_script(context, &hook.command, input, limit, cancel).await;
            let failed = |reason: String| format!("The hook `{}` {reason}", hook.command);
            match end {
                Err(error) => outcome
                    .warnings
                    .push(failed(format!("cannot run: {error}"))),
                Ok(end) => match end.code {
                    Some(0) => {
                        let output = end.output.trim();
                        if !output.is_empty() {
                            outcome.output.push(output.into());
                        }
                    }
                    Some(OBJECTS) => {
                        let why = match (end.errors.trim(), end.output.trim()) {
                            ("", "") => "It gave no reason.",
                            ("", output) => output,
                            (errors, _) => errors,
                        };
                        outcome.objection = Some(why.into());
                        return outcome;
                    }
                    Some(code) => outcome.warnings.push(failed(format!(
                        "failed with exit code {code}: {}",
                        end.errors.trim()
                    ))),
                    None if cancel.is_cancelled() => return outcome,
                    None => outcome
                        .warnings
                        .push(failed(format!("was stopped after {seconds} seconds."))),
                },
            }
        }
        outcome
    }
}

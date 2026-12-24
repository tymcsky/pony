//! The check of auto mode: the model looks at a call that would ask, and the user only hears of it if
//! it is not a normal part of the work.

use std::{sync::Weak, time::Duration};

use pony_protocol::{
    Effort, Event, ItemKind,
    model::{Block, Message},
    replace_github,
};
use pony_tools::{Access, Prepared, clip};
use tokio_util::sync::CancellationToken;

use super::{Shared, asker::Question, turn::Worker};
use crate::prompt;

const MAX_THINKING: u64 = 512;
/// The user is asked if there is no answer after this time.
const TIME_LIMIT: Duration = Duration::from_secs(90);
/// A longer call is not checked, because it would have to be shortened.
const MAX_CALL_BYTES: usize = 12_000;
/// How many of the user's last messages the check gets, and how much of each.
const MESSAGES: usize = 8;
const MAX_OWN_FILES: usize = 40;
const MESSAGE_BYTES: usize = 2_000;

pub enum Checked {
    Fine,
    /// The user has to decide, for this reason.
    Unsure(String),
    /// There was no check.
    Unknown,
    /// The user stopped the turn.
    Stopped,
}

impl Worker {
    pub async fn check_call(
        &self,
        prepared: &Prepared,
        input: &serde_json::Value,
        cancel: &CancellationToken,
    ) -> Checked {
        let kind = match &prepared.access {
            Access::Shell(_) => match self.config.context.sandbox {
                Some(_) => "Runs this command in a sandbox, which limits what it can change",
                None => "Runs this command, with all permissions of the person",
            },
            Access::Unsandboxed(_) => {
                "Runs this command outside the sandbox, with all permissions of the person"
            }
            Access::Read(_) => "Reads a file outside the project",
            Access::Write(_) => "Changes a file outside the project",
            Access::Fetch(_) => "Loads something from the web",
            Access::Mcp { .. } => "Calls a tool of a server that the person has set up",
            Access::Remember => "Keeps a note for later conversations",
            Access::Question { .. } | Access::Plan(_) | Access::Nothing => return Checked::Unknown,
        };
        let call = super::turn::detail(prepared, input);
        if call.len() > MAX_CALL_BYTES {
            return Checked::Unsure("The call is too long to be checked".into());
        }
        let call = format!("{kind}:\n{}\n{call}", prepared.title);
        let is_known = || self.checked.lock().unwrap().contains(&call);
        if is_known() {
            return Checked::Fine;
        }
        // An agent's task was written by a model, so only what the person wrote counts.
        let parent = self.config.parent.as_ref();
        let parent = parent.and_then(|parent| Weak::upgrade(&parent.shared));
        let model = match &self.config.auto.model {
            Some(model) => model.clone(),
            None => parent.as_ref().unwrap_or(&self.shared).model().0,
        };
        let _turn = tokio::select! {
            biased;
            () = cancel.cancelled() => return Checked::Stopped,
            turn = self.asker.turn_to_check(&model) => turn,
        };
        // The same call may have been checked in the meantime.
        if is_known() {
            return Checked::Fine;
        }
        let message = "Checking whether this needs you".to_owned();
        self.shared.emit(Event::Activity { message });
        let answer = tokio::time::timeout(
            TIME_LIMIT,
            self.ask_about(&call, &model, parent.as_deref(), cancel),
        )
        .await;
        match answer {
            Ok(Ok(Some(answer))) => match verdict(&answer) {
                Ok(()) => {
                    self.checked.lock().unwrap().insert(call);
                    Checked::Fine
                }
                Err(Some(why)) => Checked::Unsure(why),
                Err(None) => Checked::Unknown,
            },
            Ok(Ok(None)) => Checked::Stopped,
            Ok(Err(_)) | Err(_) => Checked::Unknown,
        }
    }

    async fn ask_about(
        &self,
        call: &str,
        model: &str,
        parent: Option<&Shared>,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let person = parent.unwrap_or(&self.shared);
        let mut text = format!(
            "Project folder: {}\n\n<person>\n{}\n</person>\n",
            self.config.context.root.display(),
            said(person)
        );
        if parent.is_some() {
            // It may have been told something else since then.
            let task = self
                .steer
                .earlier_messages()
                .first()
                .unwrap_or(&self.last_input);
            let task = clip(prompt::without_notes(task), MESSAGE_BYTES);
            text.push_str(&format!(
                "\nThe agent works on a part of this. Another agent gave it this task, which is not \
                 from the person:\n<task>\n{task}\n</task>\n"
            ));
        }
        if !self.config.auto.notes.is_empty() {
            let notes = self.config.auto.notes.join("\n- ");
            text.push_str(&format!(
                "\nThe person said about all projects:\n- {notes}\n"
            ));
        }
        let context = &self.config.context;
        if let Some(tools) = &context.tools {
            text.push_str(&format!(
                "\nPONY_TOOLS is this folder. The agent may download tools into it and run them from \
                 there, but the rest of Pony's own folder is not for it:\n{}\n",
                tools.display()
            ));
        }
        let own = context.own_files();
        let own: Vec<_> = own
            .iter()
            .map(|path| pony_tools::paths::display(&context.root, path))
            .filter(|name| !name.contains(['<', '>', '\n']))
            .take(MAX_OWN_FILES)
            .collect();
        if !own.is_empty() {
            text.push_str(&format!(
                "\nPony knows that the agent itself made these files in this session. It may delete \
                 or replace them:\n- {}\n",
                own.join("\n- ")
            ));
        }
        text.push_str(&format!("\n<call>\n{call}\n</call>\n\nALLOW or ASK?"));
        let messages = [Message::user(vec![Block::Text { text }])];
        let question = Question {
            // It takes the place in front of the server that the thread has.
            name: &self.session_id,
            model,
            effort: Effort::Low,
            system: prompt::CHECK,
            tools: &[],
            messages: &messages,
            max_thinking: MAX_THINKING,
            last_thought: prompt::ANSWER_CHECK,
            gives_way: false,
            comes_back: true,
        };
        let reply = self
            .asker
            .ask(&self.shared, question, |_| {}, || {}, cancel);
        Ok(reply.await?.map(|reply| reply.message.text()))
    }
}

/// The last messages of the person, and the first one.
pub(super) fn said(shared: &Shared) -> String {
    let mut all = Vec::new();
    shared.hub.for_each(|event| {
        if let Event::ItemCompleted { item } = event
            && let ItemKind::UserMessage { text, .. } = &item.kind
        {
            // Pony writes such messages for the person, but not what is in there.
            let text = replace_github(text, |_| "[text from GitHub]".into());
            all.push(clip(&text, MESSAGE_BYTES));
        }
    });
    if all.len() > MESSAGES {
        all.drain(1..=all.len() - MESSAGES);
    }
    all.join("\n\n")
}

/// `Err` holds what the user should decide about, or nothing if the answer makes no sense.
fn verdict(answer: &str) -> Result<(), Option<String>> {
    let answer = answer.trim().trim_matches(['*', '`']);
    if answer.trim_end_matches('.') == "ALLOW" {
        return Ok(());
    }
    let Some(why) = answer.strip_prefix("ASK") else {
        return Err(None);
    };
    let why = why.trim_start_matches([':', '*', ' ']).lines().next();
    let why = why.unwrap_or_default().trim().trim_end_matches('.');
    if why.is_empty() {
        return Err(None);
    }
    let mut letters = why.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    let why = format!("{}{}", first.unwrap_or_default(), letters.as_str());
    Err(Some(clip(&why, 300)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_allows_a_call() {
        for answer in ["ALLOW", " ALLOW.\n", "**ALLOW**"] {
            assert_eq!(verdict(answer), Ok(()));
        }
        let why = |answer| verdict(answer).unwrap_err();
        assert_eq!(
            why("ASK: it pushes to main."),
            Some("It pushes to main".into())
        );
        for answer in [
            "",
            "ASK",
            "I would ALLOW it",
            "ALLOW, or ASK: it deletes",
            "allowed",
        ] {
            assert_eq!(why(answer), None, "{answer}");
        }
    }
}

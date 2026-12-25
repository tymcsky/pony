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
const MAX_REASON: usize = 300;
/// What models put around a word to stress it.
const MARKS: [char; 3] = ['*', '`', '"'];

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
        let answer = self.answer_about(&call, &model, parent.as_deref(), cancel);
        // Without an answer the usual reason to ask is shown.
        let answer = tokio::time::timeout(TIME_LIMIT, answer).await;
        let checked = answer.unwrap_or(Checked::Unknown);
        if matches!(checked, Checked::Fine) {
            self.checked.lock().unwrap().insert(call);
        }
        checked
    }

    /// Asks a second time if the answer is not clear, which happens to small models.
    async fn answer_about(
        &self,
        call: &str,
        model: &str,
        parent: Option<&Shared>,
        cancel: &CancellationToken,
    ) -> Checked {
        let mut last = String::new();
        for ending in ["ALLOW or ASK?", prompt::CHECK_AGAIN] {
            let answer = match self.ask_about(call, ending, model, parent, cancel).await {
                Ok(Some(answer)) => answer,
                Ok(None) => return Checked::Stopped,
                Err(_) => return Checked::Unknown,
            };
            match verdict(&answer) {
                Ok(()) => return Checked::Fine,
                Err(Some(why)) => return Checked::Unsure(why),
                Err(None) => last = answer,
            }
        }
        let last = last.split_whitespace().collect::<Vec<_>>().join(" ");
        Checked::Unsure(match last.is_empty() {
            true => "The check of auto mode gave no answer".into(),
            false => format!(
                "The check of auto mode gave no clear answer: {}",
                clip(&last, MAX_REASON)
            ),
        })
    }

    async fn ask_about(
        &self,
        call: &str,
        ending: &str,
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
                "\nPONY_TOOLS is this folder. The agent may download tools into it, write scripts \
                 there and run them, but the rest of Pony's own folder is not for it:\n{}\n",
                tools.display()
            ));
        }
        text.push_str(&format!(
            "\nIn {}, the folder output and the files that end in .txt or .log only hold what programs \
             printed. The agent may read, write and delete them. The rest of that folder is not for \
             it.\n",
            context.root.join(".pony").display()
        ));
        if let Some(sandbox) = &context.sandbox {
            text.push_str(&format!(
                "\nThe temporary folder of commands, such as $env:TEMP or $TMPDIR, belongs to this \
                 session alone and is deleted with it. The agent may use it like the project:\n{}\n",
                sandbox.temp().display()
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
        text.push_str(&format!("\n<call>\n{call}\n</call>\n\n{ending}"));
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
            fixed_word: true,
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
    let lines = answer.lines().map(|line| line.trim().trim_matches(MARKS));
    let lines: Vec<_> = lines.filter(|line| !line.is_empty()).collect();
    if let Some(why) = lines.iter().find_map(|line| line.strip_prefix("ASK")) {
        let why = why.trim_matches(|c: char| c.is_whitespace() || ":.-*`\"".contains(c));
        let why = clip(&capitalized(why), MAX_REASON);
        return Err(Some(why).filter(|why| !why.is_empty()));
    }
    // Some models explain themselves before or after the word that counts.
    let ends = [lines.first(), lines.last()];
    let allows = ends.into_iter().flatten().any(|line| is_allow(line));
    match allows && !has_condition(answer) {
        true => Ok(()),
        false => Err(None),
    }
}

/// Whether a line is only this word, or the word and an explanation of it, but not a sentence such as
/// "Allow it to run first".
fn is_allow(line: &str) -> bool {
    let Some((word, rest)) = line.split_at_checked("ALLOW".len()) else {
        return false;
    };
    let rest = rest.trim_start_matches(MARKS).trim_start();
    word.eq_ignore_ascii_case("ALLOW")
        && (rest.is_empty() || rest.starts_with([':', '.', '-', '–', '—', '(']))
}

/// An answer that also names the other choice or a condition is not clear.
fn has_condition(answer: &str) -> bool {
    let mut words = answer.split(|c: char| !c.is_alphanumeric());
    words.any(|word| {
        let word = word.to_lowercase();
        ["ask", "if", "unless", "only", "but", "not", "however"].contains(&&*word)
    })
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|c| c.to_uppercase().to_string());
    first.unwrap_or_default() + letters.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_answer_allows_a_call() {
        for answer in [
            "ALLOW",
            " ALLOW.\n",
            "**ALLOW**",
            "Allow",
            "**ALLOW**: it runs the project",
            "ALLOW\n\nThis is a normal test run.",
            "It runs the game that the person asked for.\nALLOW",
        ] {
            assert_eq!(verdict(answer), Ok(()), "{answer}");
        }
        let why = |answer| verdict(answer).unwrap_err();
        assert_eq!(
            why("ASK: it pushes to main."),
            Some("It pushes to main".into())
        );
        assert_eq!(
            why("The command is odd.\n**ASK:** it deletes ALLOW.txt"),
            Some("It deletes ALLOW.txt".into())
        );
        for answer in [
            "",
            "ASK",
            "ALLOW, but only if the person agrees",
            "ALLOW: if nothing else is there",
            "Allow it to run",
            "ALLOW\nHowever, it deletes a folder.",
            "I would ALLOW it",
            "ALLOW, or ASK: it deletes",
            "allowed",
        ] {
            assert_eq!(why(answer), None, "{answer}");
        }
    }
}

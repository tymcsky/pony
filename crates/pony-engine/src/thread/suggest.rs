//! Suggestions once a turn is done: what the user could write next, and other work that could be a
//! session of its own. They are only made while nobody else needs the model.

use std::sync::Arc;

use pony_protocol::{
    Event, FollowUp,
    model::{Block, Message},
};
use tokio_util::sync::CancellationToken;

use super::{Approvals, Shared, asker::Question, turn::Worker};
use crate::prompt;

const MAX_THINKING: u64 = 256;
/// How often this starts again after somebody else needed the model.
const MAX_TRIES: u32 = 3;
/// How much room the request and the answer need.
const ROOM: u64 = 3_000;
const MAX_TASKS: usize = 3;
const MAX_NEXT_CHARS: usize = 200;
const MAX_TITLE_CHARS: usize = 80;
/// The user sees the whole text before a session starts with it, so a longer one is left out.
const MAX_PROMPT_CHARS: usize = 700;
/// How many of the earlier suggestions the model hears of.
const KNOWN: usize = 12;

/// Suggestions that are being made. Dropping it stops that.
pub struct Suggesting {
    cancel: CancellationToken,
    task: Option<tokio::task::JoinHandle<()>>,
}

impl Suggesting {
    /// Stops it. After that, it no longer uses the model and tells nobody anything.
    pub async fn stop(mut self) {
        self.cancel.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Suggesting {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

impl Worker {
    /// Begins to make suggestions, if somebody can use them.
    pub async fn suggest(&self, closing: &CancellationToken) -> Option<Suggesting> {
        let config = &self.config;
        let wanted = config.suggestions
            && config.approvals == Approvals::Ask
            && config.parent.is_none()
            && !self.messages.is_empty()
            && !self.shared.is_busy(config.agents.as_ref())
            && !self.has_news()
            && !self.goes_on();
        if !wanted {
            return None;
        }
        let limit = *self.shared.limit.lock().unwrap();
        if limit.is_some_and(|limit| self.used + ROOM > limit) {
            return None;
        }
        // Nobody should be asked for more money because of this.
        let cost = self.shared.totals.lock().unwrap().cost_usd;
        let raised = self.shared.raised.lock().await;
        if (raised.check(&config.cost_limits, &config.home, cost)).is_some() {
            return None;
        }
        drop(raised);

        let cancel = closing.child_token();
        let (shared, asker) = (self.shared.clone(), self.asker.clone());
        let (name, offer) = (self.session_id.clone(), self.offers.now());
        let stop = cancel.clone();
        let task = tokio::spawn(async move {
            let known = known(&shared);
            let messages = messages(&shared, &known);
            let (model, effort) = shared.model();
            for _ in 0..MAX_TRIES {
                // It starts like the conversation, so the server has already read nearly all of it.
                let question = Question {
                    name: &name,
                    model: &model,
                    effort,
                    system: &offer.system,
                    tools: &offer.tools,
                    messages: &messages,
                    max_thinking: MAX_THINKING,
                    last_thought: prompt::WRITE_SUGGESTIONS,
                    gives_way: true,
                    comes_back: false,
                    fixed_word: false,
                };
                let reply = asker.ask(&shared, question, |_| {}, || {}, &stop).await;
                if stop.is_cancelled() {
                    return;
                }
                match reply {
                    Ok(Some(reply)) => {
                        let (next, tasks) = read(&reply.message.text(), &known);
                        if next.is_some() || !tasks.is_empty() {
                            shared.emit(Event::Suggested { next, tasks });
                        }
                        return;
                    }
                    // Somebody else needed the model.
                    Ok(None) => {}
                    // The user did not ask for this, so they need not hear that it failed.
                    Err(_) => return,
                }
            }
        });
        Some(Suggesting {
            cancel,
            task: Some(task),
        })
    }
}

/// The titles of the work that was suggested before, the latest last.
fn known(shared: &Shared) -> Vec<String> {
    let mut titles = Vec::new();
    shared.hub.for_each(|event| {
        if let Event::Suggested { tasks, .. } = event {
            titles.extend(tasks.iter().map(|task| task.title.clone()));
        }
    });
    titles.drain(..titles.len().saturating_sub(KNOWN));
    titles
}

fn messages(shared: &Arc<Shared>, known: &[String]) -> Vec<Message> {
    let mut messages = shared.seen.lock().unwrap().to_vec();
    let text = prompt::suggest(known);
    messages.push(Message::user(vec![Block::Text { text }]));
    messages
}

/// Takes the suggestions out of an answer. What does not have the right form is left out, because
/// small models also write other things.
fn read(answer: &str, known: &[String]) -> (Option<String>, Vec<FollowUp>) {
    // Some servers leave the thoughts in the text.
    let answer = answer.rsplit("</think>").next().unwrap_or_default();
    let mut next = None;
    let mut tasks: Vec<FollowUp> = Vec::new();
    for line in answer.lines() {
        let line: String = line.replace("**", "");
        let line = line.trim_start_matches(|c: char| {
            c.is_whitespace() || c.is_ascii_digit() || "-*•.)#>`".contains(c)
        });
        let Some((kind, text)) = line.split_once(':') else {
            continue;
        };
        match kind.trim().to_ascii_uppercase().as_str() {
            "NEXT" if next.is_none() => next = clean(text, MAX_NEXT_CHARS),
            "TASK" if tasks.len() < MAX_TASKS => {
                let Some((title, prompt)) = text.split_once('|') else {
                    continue;
                };
                let title = clean(title, MAX_TITLE_CHARS);
                let prompt = clean(prompt, MAX_PROMPT_CHARS);
                let (Some(title), Some(prompt)) = (title, prompt) else {
                    continue;
                };
                let same = |other: &str| other.to_lowercase() == title.to_lowercase();
                let is_new = !known.iter().any(|title| same(title))
                    && !tasks.iter().any(|task| same(&task.title));
                if is_new {
                    tasks.push(FollowUp { title, prompt });
                }
            }
            _ => {}
        }
    }
    (next, tasks)
}

/// `None` if there is nothing in it, or too much.
fn clean(text: &str, max: usize) -> Option<String> {
    // Nothing may be in the text that the user cannot see.
    let hidden = |c: &char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
    };
    let text: String = text.chars().filter(|c| !hidden(c)).collect();
    let text = text.trim();
    let mut inside = text;
    for (start, end) in [('"', '"'), ('`', '`'), ('“', '”'), ('„', '“')] {
        let unquoted = text.strip_prefix(start).and_then(|t| t.strip_suffix(end));
        // Quotes in the middle mean that these two do not belong together.
        if let Some(unquoted) = unquoted.filter(|t| !t.contains([start, end])) {
            inside = unquoted.trim();
        }
    }
    let word = inside.trim_matches(|c: char| !c.is_alphanumeric());
    let is_none = ["", "none", "nothing", "n/a"].contains(&word.to_lowercase().as_str());
    (!is_none && inside.chars().count() <= max).then(|| inside.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn titles(tasks: &[FollowUp]) -> Vec<&str> {
        tasks.iter().map(|task| &*task.title).collect()
    }

    #[test]
    fn suggestions_are_read_in_the_forms_that_models_write() {
        let answer = "Here you go:\n**NEXT:** \"Run the tests\"\n- TASK: Fix the clock | In \
                      src/clock.rs, `now()` ignores the time zone: use the local one.\n2. task: \
                      Update the README | It names the old flag.";
        let (next, tasks) = read(answer, &[]);
        assert_eq!(next.as_deref(), Some("Run the tests"));
        assert_eq!(titles(&tasks), ["Fix the clock", "Update the README"]);
        assert!(tasks[0].prompt.starts_with("In src/clock.rs, `now()`"));
        assert!(tasks[0].prompt.ends_with("zone: use the local one."));
    }

    #[test]
    fn nothing_is_made_of_an_answer_without_suggestions() {
        for answer in [
            "",
            "NEXT: none",
            "NEXT: (none)\nTASK: none",
            "NEXT:\nTASK: a | \nTASK: only a title",
            "<think>NEXT: a thought\n</think>NEXT: None.",
            "I would run the tests next.",
        ] {
            assert_eq!(read(answer, &[]), (None, Vec::new()), "{answer}");
        }
        let long = format!("NEXT: {0}\nTASK: a | {0}", "x".repeat(MAX_PROMPT_CHARS + 1));
        assert_eq!(read(&long, &[]), (None, Vec::new()));
    }

    #[test]
    fn work_is_suggested_once_and_not_too_much_of_it() {
        let answer = "TASK: A | a\nTASK: b | b\nTASK: B | c\nTASK: C | c\nTASK: D | d\nTASK: E | e";
        let (_, tasks) = read(answer, &["a".into()]);
        assert_eq!(titles(&tasks), ["b", "C", "D"]);
    }

    #[test]
    fn hidden_characters_are_taken_out() {
        let (next, _) = read("NEXT: Say \u{202e}\"hi\"\u{200b} and\u{1b} \"bye\"", &[]);
        assert_eq!(next.as_deref(), Some("Say \"hi\" and \"bye\""));
    }
}

//! Watches a reply while it arrives, and ends it if the model does not get out of a rut by itself.

use pony_protocol::model::{Block, Message, Role, ToolSpec};
use pony_providers::{ErrorKind, ProviderError, Stop, StreamPart, calls_without_wait};

use super::{
    repeats::{self, Repeats},
    rethinking::Rethinking,
    turn::answer,
};

const DECIDE: &str = "<note>\nYou went over the same thoughts again and again, so your thinking was \
                      stopped. Do not weigh it up once more. Take the simplest option that does what was \
                      asked, and act on it now: make the next call, or write your answer. If only the \
                      person can decide, ask them.\n</note>";

/// What a model cannot get out of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rut {
    /// It writes the same text over and over.
    Text,
    /// It writes calls as text and does not wait for their results.
    Calls,
    /// It goes round in its thoughts, in other words each time.
    Thoughts,
}

impl Rut {
    /// Another try usually goes well, because the model chooses its words anew.
    pub fn error(self) -> ProviderError {
        let message = match self {
            Rut::Text => "The model wrote the same text over and over",
            Rut::Calls => "The model did not wait for the results of its calls",
            Rut::Thoughts => "The model went round in circles in its thoughts",
        };
        ProviderError {
            kind: ErrorKind::Other,
            message: message.into(),
            too_long: false,
            retryable: true,
        }
    }
}

/// How much more of an answer there has to be before Pony looks for calls in it again.
const STEP: usize = 100;

/// Other data can stand around an answer that is written as data, but not so much of it.
const MAX_BEHIND_ANSWER: usize = 1_000;

/// Follows one reply.
#[derive(Default)]
pub struct Watch<'a> {
    tools: &'a [ToolSpec],
    repeats: Repeats,
    thoughts: Rethinking,
    /// What the model wrote as its answer.
    answer: String,
    /// How long the answer was when Pony last looked for calls in it.
    looked_at: usize,
    /// The reply up to where it should have waited.
    calls: Option<Message>,
}

impl<'a> Watch<'a> {
    pub fn new(tools: &'a [ToolSpec]) -> Self {
        Watch {
            tools,
            ..Self::default()
        }
    }

    pub fn add(&mut self, part: &StreamPart) -> Option<Rut> {
        match part {
            StreamPart::Reasoning(text) => {
                if self.repeats.add(text) {
                    return Some(Rut::Text);
                }
                self.thoughts.add(text).then_some(Rut::Thoughts)
            }
            StreamPart::Text(text) => {
                self.answer.push_str(text);
                let is_repeating = self.repeats.add(text);
                self.is_over().or(is_repeating.then_some(Rut::Text))
            }
            StreamPart::ToolCall { .. } => {
                *self = Self::new(self.tools);
                None
            }
        }
    }

    /// Whether something came that nothing useful can follow.
    fn is_over(&mut self) -> Option<Rut> {
        if self.answer.len() < self.looked_at + STEP {
            return None;
        }
        self.looked_at = self.answer.len();
        if self.does_not_wait() {
            return Some(Rut::Calls);
        }
        let answered = answer::in_data(&self.answer);
        let goes_on = |text: String| self.answer.len() > text.len() + MAX_BEHIND_ANSWER;
        answered.is_some_and(goes_on).then_some(Rut::Text)
    }

    fn does_not_wait(&mut self) -> bool {
        self.calls = calls_without_wait(&self.answer, self.tools);
        self.calls.is_some()
    }
}

/// The least that counts as an answer.
const MIN_ANSWER: usize = 40;

impl Watch<'_> {
    /// What of the reply counts although it ended in a rut.
    pub fn usable(&mut self, rut: Rut) -> Option<(Message, Stop)> {
        match rut {
            Rut::Text => Some((self.answer_before_repeats()?, Stop::EndTurn)),
            Rut::Calls => Some((self.calls.take()?, Stop::ToolUse)),
            Rut::Thoughts => None,
        }
    }

    /// The answer that the model gave before it began to repeat itself. Some small models do not find the end of
    /// their reply after it, and would do the same in the next try.
    fn answer_before_repeats(&self) -> Option<Message> {
        let before = repeats::before(&self.answer);
        let text = match self.writes_data() {
            true => answer::in_data(&before)?,
            false => before.trim().to_owned(),
        };
        (text.len() >= MIN_ANSWER).then(|| Message {
            role: Role::Assistant,
            content: vec![Block::Text { text }],
            raw: None,
        })
    }

    /// Whether the model writes a plan or a call as data, in place of an answer. A part of that says nothing to
    /// the person.
    pub fn writes_data(&self) -> bool {
        let text = self.answer.trim_start();
        let text = text.strip_prefix("```json").unwrap_or(text);
        text.trim_start().starts_with(['{', '['])
    }
}

/// Tells the model to decide, for the next try. The note is not saved, because the thoughts that it is
/// about are not in the conversation either.
pub fn tell(messages: &mut Vec<Message>) {
    let note = Block::Text {
        text: DECIDE.into(),
    };
    match messages.last_mut() {
        Some(last) if last.content.contains(&note) => {}
        Some(last) if last.role == Role::User => last.content.push(note),
        _ => messages.push(Message::user(vec![note])),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_answer_with_repeats_behind_it_still_counts() {
        let answer = "The last page was missing, because the number of pages was rounded down.";
        let watch = |start: &str| {
            let mut watch = Watch::default();
            let mut texts = std::iter::once(start).chain(std::iter::repeat("\n\nAll done now."));
            while watch
                .add(&StreamPart::Text(texts.next().unwrap().into()))
                .is_none()
            {}
            watch.answer_before_repeats()
        };
        assert_eq!(watch(answer).unwrap().text(), answer);
        assert!(watch("Hm.").is_none());
        let plan =
            "{\n  \"plan\": \"Read the file and then write the tests for it\",\n  \"steps\": [";
        assert!(watch(plan).is_none());
        assert!(watch(&format!("```json\n{plan}")).is_none());
        let data = format!("{{\"final_answer\": \"{answer}\",\n");
        assert_eq!(watch(&data).unwrap().text(), answer);
        // It goes on with something else each time.
        let mut watch = Watch::default();
        let mut add = |text: String| watch.add(&StreamPart::Text(text));
        assert_eq!(add(data), None);
        let rut = (0..200).find_map(|i| add(format!("  \"note {i}\": \"All is done\",\n")));
        assert_eq!(rut, Some(Rut::Text));
        assert_eq!(watch.usable(Rut::Text).unwrap().0.text(), answer);
    }
}

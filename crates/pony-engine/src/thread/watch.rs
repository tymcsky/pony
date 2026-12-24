//! Watches a reply while it arrives, and ends it if the model does not get out of a rut by itself.

use pony_protocol::model::{Block, Message, Role};
use pony_providers::{ErrorKind, ProviderError, StreamPart};

use super::{repeats::Repeats, rethinking::Rethinking};

const DECIDE: &str = "<note>\nYou went over the same thoughts again and again, so your thinking was \
                      stopped. Do not weigh it up once more. Take the simplest option that does what was \
                      asked, and act on it now: make the next call, or write your answer. If only the \
                      person can decide, ask them.\n</note>";

/// What a model cannot get out of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rut {
    /// It writes the same text over and over.
    Text,
    /// It goes round in its thoughts, in other words each time.
    Thoughts,
}

impl Rut {
    /// Another try usually goes well, because the model chooses its words anew.
    pub fn error(self) -> ProviderError {
        let message = match self {
            Rut::Text => "The model wrote the same text over and over",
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

/// Follows one reply.
#[derive(Default)]
pub struct Watch {
    repeats: Repeats,
    thoughts: Rethinking,
}

impl Watch {
    pub fn add(&mut self, part: &StreamPart) -> Option<Rut> {
        match part {
            StreamPart::Reasoning(text) => {
                if self.repeats.add(text) {
                    return Some(Rut::Text);
                }
                self.thoughts.add(text).then_some(Rut::Thoughts)
            }
            StreamPart::Text(text) => self.repeats.add(text).then_some(Rut::Text),
            StreamPart::ToolCall { .. } => {
                *self = Self::default();
                None
            }
        }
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

//! Asks for the check at the end of the agent's own conversation. A server on the user's computer often keeps
//! only one conversation ready. A check with a prompt of its own takes that place, and then the server has to
//! read the whole conversation again. It has already read nearly all of this one.

use std::{borrow::Cow, sync::Arc};

use pony_protocol::{
    Effort,
    model::{Block, Message},
};
use tokio_util::sync::CancellationToken;

use super::MAX_THINKING;
use crate::{
    prompt,
    thread::{
        aside::open_results,
        asker::{MAX_OUTPUT, Question},
        offer::Offer,
        turn::{Worker, answer},
    },
};

/// The conversation with the question of the check at its end.
pub(super) struct Chat {
    offer: Arc<Offer>,
    effort: Effort,
    messages: Vec<Message>,
}

impl Worker {
    /// `None` if the check has to be a request of its own: because another model makes it, because the server
    /// has room for any number of conversations, so that the shorter request is better, or because the
    /// conversation is too long for one more question.
    pub(super) fn chat_for_check(&self, model: &str, question: &str) -> Option<Chat> {
        let (own, effort) = self.shared.model();
        if own != model {
            return None;
        }
        let (server, _) = self.config.server(model).ok()?;
        server.lane.limit()?;
        let known = self.shared.seen.lock().unwrap().clone();
        let mut blocks = open_results(&known);
        blocks.push(Block::Text {
            text: prompt::check_in_chat(question),
        });
        if !self.has_room_for(&blocks) {
            return None;
        }
        let mut messages = known.to_vec();
        messages.push(Message::user(blocks));
        Some(Chat {
            offer: self.offers.now(),
            effort,
            messages,
        })
    }

    fn has_room_for(&self, blocks: &[Block]) -> bool {
        let limit = *self.shared.limit.lock().unwrap();
        limit.is_none_or(|limit| self.used > 0 && self.expected(blocks) + MAX_OUTPUT <= limit)
    }

    /// The answer, or `None` if the user stopped the turn.
    pub(super) async fn ask_in_chat(
        &self,
        chat: &Chat,
        model: &str,
        cancel: &CancellationToken,
    ) -> Result<Option<String>, String> {
        // Everything before the question has to be as in the work, or the server reads it again.
        let tools = match self.answers_by_call() {
            true => answer::with_tool(&chat.offer.tools),
            false => Cow::Borrowed(&chat.offer.tools[..]),
        };
        let question = Question {
            name: &self.session_id,
            model,
            effort: chat.effort,
            system: &chat.offer.system,
            tools: &tools,
            messages: &chat.messages,
            max_thinking: MAX_THINKING,
            last_thought: prompt::ANSWER_CHECK,
            gives_way: false,
            comes_back: true,
            fixed_word: true,
        };
        let reply = self
            .asker
            .ask(&self.shared, question, |_| {}, || {}, cancel);
        Ok(reply.await?.map(|mut reply| {
            // A call in it is not run, but the answer may have come as one.
            answer::settle(&mut reply);
            reply.message.text()
        }))
    }
}

//! The side chat: questions about the work while it goes on. The answers know the conversation, but
//! the conversation never hears of them.

use std::sync::{Arc, Mutex};

use pony_protocol::{
    Aside, AsideState, Event, NoticeLevel,
    model::{Block, Message, Role},
    new_id,
};
use pony_providers::StreamPart;
use tokio_util::sync::CancellationToken;

use super::{
    Shared,
    asker::{Asker, Question},
    offer::{Offer, Offers},
};
use crate::prompt;

const MAX_THINKING: u64 = 1_024;

pub struct SideChat {
    asker: Arc<Asker>,
    session_id: String,
    /// The same as in the conversation, so that the server need not read it again.
    offers: Arc<Offers>,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    /// The questions so far, with their answers.
    rounds: Vec<(String, String)>,
    /// Stops the answer that is being written.
    running: Option<CancellationToken>,
}

impl SideChat {
    pub fn new(asker: Arc<Asker>, session_id: String, offers: Arc<Offers>) -> Self {
        SideChat {
            asker,
            session_id,
            offers,
            state: Mutex::default(),
        }
    }

    /// What each request starts with.
    pub fn offer(&self) -> Arc<Offer> {
        self.offers.now()
    }

    /// Answers a question. Only one at a time.
    pub fn ask(self: &Arc<Self>, shared: &Arc<Shared>, question: String) {
        let stop = CancellationToken::new();
        let rounds = {
            let mut state = self.state.lock().unwrap();
            if state.running.is_some() {
                let message = "The side chat still answers the question before.";
                shared.hub.notice(NoticeLevel::Error, message);
                return;
            }
            state.running = Some(stop.clone());
            state.rounds.clone()
        };
        let (chat, shared) = (self.clone(), shared.clone());
        tokio::spawn(async move {
            let mut aside = Aside {
                id: new_id(),
                question,
                answer: String::new(),
                state: AsideState::Working,
            };
            let emit = |aside: &Aside| {
                let aside = aside.clone();
                shared.hub.emit(Event::AsideChanged { aside });
            };
            emit(&aside);
            let result = chat.answer(&shared, &rounds, &aside, &stop).await;
            {
                let mut state = chat.state.lock().unwrap();
                // It may have been closed, and a new one begun.
                let is_mine = !stop.is_cancelled();
                if is_mine {
                    state.running = None;
                }
                (aside.answer, aside.state) = match result {
                    Ok(Some(answer)) => {
                        if is_mine {
                            let round = (aside.question.clone(), answer.clone());
                            state.rounds.push(round);
                        }
                        (answer, AsideState::Done)
                    }
                    Ok(None) => (String::new(), AsideState::Stopped),
                    Err(message) => (message, AsideState::Failed),
                };
            }
            emit(&aside);
        });
    }

    /// Stops the answer that is being written, and forgets the questions.
    pub fn end(&self) {
        let state = std::mem::take(&mut *self.state.lock().unwrap());
        if let Some(running) = state.running {
            running.cancel();
        }
    }

    async fn answer(
        &self,
        shared: &Shared,
        rounds: &[(String, String)],
        aside: &Aside,
        stop: &CancellationToken,
    ) -> Result<Option<String>, String> {
        let known = shared.seen.lock().unwrap().clone();
        let messages = messages(&known, rounds, &aside.question);
        let (model, effort) = shared.model();
        let offer = self.offers.now();
        let question = Question {
            name: &format!("{}-aside", self.session_id),
            model: &model,
            effort,
            system: &offer.system,
            tools: &offer.tools,
            messages: &messages,
            max_thinking: MAX_THINKING,
            last_thought: prompt::ANSWER_ASIDE,
            gives_way: false,
            comes_back: false,
            fixed_word: false,
        };
        let on_part = |part| {
            if let StreamPart::Text(text) = part {
                shared.hub.emit(Event::AsideDelta {
                    id: aside.id.clone(),
                    text,
                });
            }
        };
        let reply = self
            .asker
            .ask(shared, question, on_part, || {}, stop)
            .await?;
        let Some(reply) = reply else {
            return Ok(None);
        };
        match reply.message.text().trim() {
            "" => Err("There was no answer. Ask it in another way, or in the main chat.".into()),
            answer => Ok(Some(answer.to_owned())),
        }
    }
}

/// Results for the calls that the conversation ends with. Each call needs one, but they are not there yet.
pub(super) fn open_results(messages: &[Message]) -> Vec<Block> {
    let last = messages.last().filter(|last| last.role == Role::Assistant);
    let calls = last.into_iter().flat_map(Message::tool_uses);
    calls
        .map(|call| Block::ToolResult {
            tool_use_id: call.id.into(),
            text: "[This call has not finished yet.]".into(),
            image: None,
            is_error: false,
        })
        .collect()
}

/// The conversation so far, with the questions after it.
fn messages(known: &[Message], rounds: &[(String, String)], question: &str) -> Vec<Message> {
    let mut messages = known.to_vec();
    let mut blocks = open_results(&messages);
    let answered = rounds
        .iter()
        .map(|(asked, answer)| (asked.as_str(), Some(answer)));
    for (question, answer) in answered.chain([(question, None)]) {
        blocks.push(Block::Text {
            text: prompt::aside(question),
        });
        let blocks = std::mem::take(&mut blocks);
        match messages.last_mut() {
            Some(last) if last.role == Role::User => last.content.extend(blocks),
            _ => messages.push(Message::user(blocks)),
        }
        if let Some(answer) = answer {
            messages.push(Message {
                role: Role::Assistant,
                content: vec![Block::Text {
                    text: answer.clone(),
                }],
                raw: None,
            });
        }
    }
    messages
}

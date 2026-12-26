//! Asks the model for a reply, and shows it while it arrives.

use std::{borrow::Cow, time::Duration};

use pony_protocol::{Event, Item, ItemKind, NoticeLevel, Usage, model::Message, new_id};
use pony_providers::{ErrorKind, ModelReply, ModelRequest, Stop, StreamPart, Tuning, model_info};
use tokio::sync::mpsc::unbounded_channel;
use tokio_util::sync::CancellationToken;

use super::{SMALL_CONTEXT, Worker, answer, garbled};
use crate::{
    prompt,
    server::Server,
    settings::ModelSettings,
    thread::{
        Shared, pictures,
        watch::{self, Rut, Watch},
    },
};

/// How often a reply that broke off is requested again.
const MAX_RETRIES: u32 = 3;
/// The same for one in which the model did not get out of a rut. Such a reply takes long, and what led
/// to it is still in the conversation.
const MAX_RUTS: u32 = 2;

/// Why there is no reply.
pub(super) struct Failure {
    pub message: String,
    pub cause: Cause,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Cause {
    /// The conversation is too long for the model.
    TooLong,
    /// The server could not take a picture.
    Picture,
    /// The model did not get out of a rut.
    Circles,
    Other,
}

/// What a request is for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Purpose {
    Turn,
    Summary,
    SummaryOfTranscript,
}

impl Worker {
    /// Asks the model for the next reply. `None` means that the user stopped it. Only the
    /// replies of a turn are shown while they arrive.
    pub(super) async fn request(
        &self,
        messages: &[Message],
        purpose: Purpose,
        cancel: &CancellationToken,
    ) -> Result<Option<ModelReply>, Failure> {
        let hub = &self.shared.hub;
        let quiet = purpose != Purpose::Turn;
        // They stay in the conversation, for a change back to a model that sees them.
        let mut seen = Cow::Borrowed(messages);
        if self.sees == Some(false) && messages.iter().any(|m| pictures::count(&m.content) > 0) {
            pictures::leave_out(seen.to_mut());
        }
        // Without the conversation, tools would only mislead the model.
        let offer = self.offers.now();
        let (system, tools) = match purpose {
            Purpose::SummaryOfTranscript => (prompt::SUMMARIZER, &[][..]),
            _ => (offer.system.as_str(), &offer.tools[..]),
        };
        let tools = match purpose {
            Purpose::Turn if self.answers_by_call() => answer::with_tool(tools),
            _ => Cow::Borrowed(tools),
        };
        let (mut retries, mut ruts) = (0, 0);
        let mut must_call = false;
        let mut thrown_away = 0;
        loop {
            let (model, effort) = self.shared.model.lock().unwrap().clone();
            let (server, name) = self.config.server(&model).map_err(|message| Failure {
                message,
                cause: Cause::Other,
            })?;
            let mut tuning = self.tuning(&model, server, purpose);
            tuning.must_call |= must_call;
            let request = ModelRequest {
                model: name,
                effort,
                system,
                tools: &tools,
                messages: &seen,
                max_output: self.max_output(&model, purpose),
                tuning,
            };
            let is_main = self.config.parent.is_none();
            let on_wait = || {
                let message = "Waiting until the model is free".to_owned();
                hub.emit(Event::Activity { message });
            };
            let permit = tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(None),
                permit = server.lane.enter(&self.session_id, is_main, on_wait) => permit,
            };
            let (sender, mut parts) = unbounded_channel();
            let mut streamed = Streamed::default();
            let mut watch = Watch::new(&tools);
            let mut rut = None;
            // In a block of its own, so that the server hears at once if nobody waits any more.
            let outcome = {
                let send = server.provider.send(request, &sender);
                tokio::pin!(send);
                loop {
                    tokio::select! {
                        biased;
                        () = cancel.cancelled() => break None,
                        Some(part) = parts.recv() => {
                            rut = watch.add(&part);
                            if !quiet {
                                streamed.add(part, &self.shared);
                            }
                            if let Some(rut) = rut {
                                break Some(Err(rut.error()));
                            }
                        }
                        reply = &mut send => break Some(reply),
                    }
                }
            };
            while let Ok(part) = parts.try_recv() {
                if !quiet {
                    streamed.add(part, &self.shared);
                }
            }
            streamed.finish(&self.shared);
            let error = match outcome {
                None => return Ok(None),
                Some(Ok(mut reply)) => {
                    if let Some(kind) = answer::settle(&mut reply) {
                        streamed.current = Some((new_id(), kind));
                        streamed.finish(&self.shared);
                    }
                    if reply.stop == Stop::ToolUse {
                        permit.keep();
                    }
                    self.asker.record_usage(&self.shared, &model, &reply, false);
                    let is_garbled = reply
                        .message
                        .tool_uses()
                        .any(|call| garbled::is_garbled(&self.understand(call), &tools));
                    if is_garbled && purpose == Purpose::Turn && thrown_away < garbled::MAX {
                        thrown_away += 1;
                        let message = "The model wrote a garbled call. Asking it once more.";
                        hub.notice(NoticeLevel::Warning, message);
                        continue;
                    }
                    return Ok(Some(reply));
                }
                Some(Err(error)) => error,
            };
            if purpose == Purpose::Turn
                && let Some((message, stop)) = rut.and_then(|rut| watch.usable(rut))
            {
                if stop == Stop::ToolUse {
                    permit.keep();
                }
                return Ok(Some(ModelReply {
                    message,
                    stop,
                    usage: Usage::default(),
                    model: model.clone(),
                }));
            }
            ruts += u32::from(rut.is_some());
            if !error.retryable || retries == MAX_RETRIES || ruts > MAX_RUTS {
                return Err(Failure {
                    message: match error.kind {
                        ErrorKind::Credentials => {
                            format!("{error}\nCheck your API key with `pony auth status`.")
                        }
                        _ => error.to_string(),
                    },
                    cause: match () {
                        () if error.too_long => Cause::TooLong,
                        () if rut.is_some() => Cause::Circles,
                        () if pictures::is_refusal(&error) => Cause::Picture,
                        () => Cause::Other,
                    },
                });
            }
            // It wanted to do something, and the next plan would end in the same way.
            must_call |= rut == Some(Rut::Text) && purpose == Purpose::Turn && watch.writes_data();
            if rut == Some(Rut::Thoughts) {
                watch::tell(seen.to_mut());
            }
            drop(permit);
            let delay = Duration::from_secs(1 << retries);
            retries += 1;
            let seconds = delay.as_secs();
            hub.notice(
                NoticeLevel::Warning,
                format!("The reply broke off ({error}). Trying again in {seconds} s."),
            );
            tokio::select! {
                () = cancel.cancelled() => return Ok(None),
                () = tokio::time::sleep(delay) => {}
            }
        }
    }

    /// Keeps a small local model from thinking until its whole context is full.
    fn max_output(&self, model: &str, purpose: Purpose) -> Option<u64> {
        let own = ModelSettings::find(&self.config.models, model);
        if let Some(max) = own.and_then(|settings| settings.max_output_tokens) {
            return Some(max);
        }
        let limit = (*self.shared.limit.lock().unwrap())?;
        let is_small = model_info(model).is_none() && limit <= SMALL_CONTEXT;
        let share = match purpose {
            Purpose::Turn => 4,
            // More would soon bring the next summary.
            _ => 8,
        };
        is_small.then_some((limit / share).max(1_024))
    }

    /// The user's settings for the model. If the server can do it, a small model also has to stop
    /// thinking at some point, and then it acts.
    fn tuning(&self, model: &str, server: &Server, purpose: Purpose) -> Tuning {
        let own = ModelSettings::find(&self.config.models, model);
        let mut tuning = own.map(ModelSettings::tuning).unwrap_or_default();
        if let Some(limit) = *self.shared.limit.lock().unwrap()
            && limit <= SMALL_CONTEXT
            && server.provider.limits_thinking()
        {
            let max = (limit / 24).max(512);
            let max = *tuning.max_thinking_tokens.get_or_insert(max);
            if purpose != Purpose::Turn {
                tuning.max_thinking_tokens = Some((max / 4).max(256));
                tuning.last_thought = Some(prompt::WRITE_SUMMARY);
            }
        }
        tuning.must_call =
            purpose == Purpose::Turn && (self.steer.must_call || self.answers_by_call());
        tuning
    }
}

/// Turns the parts of a reply into items while they arrive.
#[derive(Default)]
struct Streamed {
    current: Option<(String, ItemKind)>,
}

impl Streamed {
    fn add(&mut self, part: StreamPart, shared: &Shared) {
        let (chunk, reasoning) = match part {
            StreamPart::Text(chunk) => (chunk, false),
            StreamPart::Reasoning(chunk) => (chunk, true),
            StreamPart::ToolCall { name } => {
                self.finish(shared);
                let message = match name.as_str() {
                    answer::TOOL => "Writing the answer".to_owned(),
                    _ => format!("Preparing {name}"),
                };
                shared.hub.emit(Event::Activity { message });
                return;
            }
        };
        if chunk.is_empty() {
            return;
        }
        let same = matches!(
            (&self.current, reasoning),
            (Some((_, ItemKind::Reasoning { .. })), true)
                | (Some((_, ItemKind::AgentMessage { .. })), false)
        );
        if !same {
            self.finish(shared);
            let text = String::new();
            let kind = match reasoning {
                true => ItemKind::Reasoning { text },
                false => ItemKind::AgentMessage { text },
            };
            let id = new_id();
            let item = Item {
                id: id.clone(),
                kind: kind.clone(),
            };
            shared.hub.emit(Event::ItemStarted { item });
            self.current = Some((id, kind));
        }
        if let Some((id, ItemKind::Reasoning { text } | ItemKind::AgentMessage { text })) =
            &mut self.current
        {
            text.push_str(&chunk);
            shared.hub.emit(Event::ItemDelta {
                item_id: id.clone(),
                text: chunk,
            });
        }
    }

    fn finish(&mut self, shared: &Shared) {
        if let Some((id, kind)) = self.current.take() {
            let item = Item { id, kind };
            shared.hub.emit(Event::ItemCompleted { item });
        }
    }
}

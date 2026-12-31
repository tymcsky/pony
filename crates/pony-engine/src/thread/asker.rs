//! Requests to the model that are not a step of the work: answers in the side chat, the check of a
//! call in auto mode, and suggestions.

use std::{collections::BTreeMap, path::PathBuf, sync::Weak};

use pony_protocol::{
    Effort, Event,
    model::{Message, ToolSpec},
};
use pony_providers::{ModelReply, ModelRequest, StreamPart, cost_usd};
use tokio::sync::{OwnedMutexGuard, mpsc::unbounded_channel};
use tokio_util::sync::CancellationToken;

use super::{Shared, ThreadConfig};
use crate::{
    server::{OtherServers, Server, find_server},
    settings::ModelSettings,
    spending,
};

/// The longest reply, for a model that says how long its conversations can be.
pub(super) const MAX_OUTPUT: u64 = 4_096;

/// Knows the servers of a thread, and counts what the requests cost.
pub struct Asker {
    server: Server,
    other_servers: OtherServers,
    models: BTreeMap<String, ModelSettings>,
    home: PathBuf,
    parent: Option<Weak<Shared>>,
}

pub struct Question<'a> {
    /// Requests with the same name take turns.
    pub name: &'a str,
    pub model: &'a str,
    pub effort: Effort,
    pub system: &'a str,
    pub tools: &'a [ToolSpec],
    pub messages: &'a [Message],
    pub max_thinking: u64,
    /// Ends the thoughts of a model that thinks for longer.
    pub last_thought: &'static str,
    /// Whether it waits until nobody else uses the server, and stops once somebody else needs it.
    pub gives_way: bool,
    /// Whether the thread goes on with its work right after this, so that it should keep its place in
    /// front of the server.
    pub comes_back: bool,
    /// Whether the answer has to begin with a certain word. The model may have used it in its thoughts,
    /// so nothing may keep it from repeating words.
    pub fixed_word: bool,
}

impl Asker {
    pub fn new(config: &ThreadConfig) -> Self {
        Asker {
            server: config.server.clone(),
            other_servers: config.other_servers.clone(),
            models: config.models.clone(),
            home: config.home.clone(),
            parent: config.parent.as_ref().map(|parent| parent.shared.clone()),
        }
    }

    /// Waits for the turn to check a call with this model.
    pub async fn turn_to_check(&self, model: &str) -> Option<OwnedMutexGuard<()>> {
        let found = find_server(&self.server, &self.other_servers, &self.models, model);
        // The request says why there is no server.
        found.ok()?.0.lane.check().await
    }

    /// Asks once. `None` means that it was stopped, or gave way.
    pub async fn ask(
        &self,
        shared: &Shared,
        question: Question<'_>,
        mut on_part: impl FnMut(StreamPart),
        on_wait: impl FnOnce(),
        cancel: &CancellationToken,
    ) -> Result<Option<ModelReply>, String> {
        let Question {
            name,
            model,
            effort,
            system,
            tools,
            messages,
            max_thinking,
            last_thought,
            gives_way,
            comes_back,
            fixed_word,
        } = question;
        let (server, model_name) =
            find_server(&self.server, &self.other_servers, &self.models, model)?;
        let own = ModelSettings::find(&self.models, model);
        let mut tuning = own.map(ModelSettings::tuning).unwrap_or_default();
        if server.provider.limits_thinking() {
            let max = tuning.max_thinking_tokens.unwrap_or(max_thinking);
            tuning.max_thinking_tokens = Some(max.min(max_thinking));
            tuning.last_thought = Some(last_thought);
        }
        if fixed_word {
            tuning.presence_penalty = None;
            tuning.repeat_penalty = None;
        }
        let request = ModelRequest {
            model: model_name,
            effort,
            system,
            tools,
            messages,
            max_output: Some(MAX_OUTPUT),
            tuning,
        };
        let permit = tokio::select! {
            biased;
            () = cancel.cancelled() => return Ok(None),
            permit = async {
                match gives_way {
                    true => server.lane.enter_idle(name).await,
                    false => server.lane.enter(name, true, on_wait).await,
                }
            } => permit,
        };
        let (sender, mut parts) = unbounded_channel();
        let send = server.provider.send(request, &sender);
        tokio::pin!(send);
        let reply = loop {
            tokio::select! {
                biased;
                () = cancel.cancelled() => return Ok(None),
                () = server.lane.needed(), if gives_way => return Ok(None),
                Some(part) = parts.recv() => on_part(part),
                reply = &mut send => break reply,
            }
        };
        while let Ok(part) = parts.try_recv() {
            on_part(part);
        }
        let reply = reply.map_err(|error| error.to_string())?;
        if comes_back {
            permit.keep();
        }
        self.record_usage(shared, model, &reply, true);
        Ok(Some(reply))
    }

    /// Counts what a request used, also for the thread that this one works for.
    pub fn record_usage(&self, shared: &Shared, model: &str, reply: &ModelReply, aside: bool) {
        let own = ModelSettings::find(&self.models, model);
        let own = own.and_then(|own| own.cost_usd(&reply.usage));
        let cost = own.or_else(|| cost_usd(&reply.model, &reply.usage));
        shared.add_usage(reply.usage, cost);
        if let Some(cost) = cost.filter(|cost| *cost > 0.0) {
            spending::record(&self.home, cost);
        }
        if let Some(parent) = self.parent.as_ref().and_then(Weak::upgrade) {
            parent.add_usage(reply.usage, cost);
        }
        shared.hub.emit(Event::UsageUpdated {
            model: reply.model.clone(),
            usage: reply.usage,
            cost_usd: cost,
            aside,
        });
    }
}

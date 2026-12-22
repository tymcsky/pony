//! A thread: one conversation, and the task that works on it.

mod hub;
mod turn;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use poney_protocol::{
    Command, Decision, Effort, Event, EventEnvelope, ImageData, NoticeLevel, TurnStatus, Usage,
    model::{Message, ToolSpec},
    new_id, now_ms,
};
use poney_providers::Provider;
use poney_store::{Session, SessionMeta, Store, StoreError};
use poney_tools::{Tool, ToolContext};
use tokio::{
    sync::{Notify, mpsc::UnboundedReceiver, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{Gate, instructions, prompt};
use hub::Hub;
use turn::Worker;

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error(transparent)]
    Store(#[from] StoreError),
}

/// What happens to a call that needs the user's permission.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Approvals {
    /// Wait for an answer.
    Ask,
    /// Decline, because nobody is there to answer.
    Decline,
}

pub struct ThreadConfig {
    pub provider: Arc<dyn Provider>,
    pub store: Store,
    /// Poney's own folder, for the user's instruction files.
    pub home: PathBuf,
    pub model: String,
    pub effort: Effort,
    pub tools: Vec<Arc<dyn Tool>>,
    pub context: ToolContext,
    pub gate: Gate,
    pub approvals: Approvals,
    /// The most model requests in one turn.
    pub max_requests: Option<u32>,
    /// The most the whole session may cost.
    pub max_cost_usd: Option<f64>,
}

/// What a session has used so far.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub usage: Usage,
    pub cost_usd: f64,
    /// Whether a model without a known price was used, so that the cost is too low.
    pub cost_incomplete: bool,
}

impl Totals {
    fn add(&mut self, usage: Usage, cost: Option<f64>) {
        self.usage += usage;
        self.cost_usd += cost.unwrap_or(0.0);
        self.cost_incomplete |= cost.is_none();
    }

    /// `None` if the price of a model is not known.
    pub fn known_cost(&self) -> Option<f64> {
        (!self.cost_incomplete).then_some(self.cost_usd)
    }
}

struct Input {
    text: String,
    images: Vec<ImageData>,
}

/// What the client side and the working task share.
struct Shared {
    hub: Hub,
    inputs: Mutex<VecDeque<Input>>,
    wake: Notify,
    approvals: Mutex<HashMap<String, oneshot::Sender<Decision>>>,
    /// Cancels the turn that is running.
    turn: Mutex<Option<CancellationToken>>,
    model: Mutex<(String, Effort)>,
    totals: Mutex<Totals>,
}

/// A handle to a thread. Dropping it stops the work.
pub struct Thread {
    id: String,
    shared: Arc<Shared>,
    closing: CancellationToken,
    task: Option<JoinHandle<()>>,
}

impl Thread {
    /// Starts a new session. It must be called inside a Tokio runtime.
    pub fn start(config: ThreadConfig) -> Result<Self, EngineError> {
        let meta = SessionMeta {
            id: new_id(),
            created_ms: now_ms(),
            cwd: config.context.root.clone(),
            model: config.model.clone(),
            effort: config.effort,
            system: prompt::SYSTEM.into(),
            tools: config.tools.iter().map(|tool| tool.spec()).collect(),
            poney_version: env!("CARGO_PKG_VERSION").into(),
        };
        let writer = config.store.create(meta.clone())?;
        let instructions = instructions::load(&config.home, &config.context.root);
        let opening = prompt::opening(&config.context.root, &config.context.shell, &instructions);
        let hub = Hub::new(meta.id.clone(), Vec::new(), writer);
        let thread = Self::spawn(config, meta, Vec::new(), Some(opening), hub, false);
        for message in instructions.warnings {
            thread.shared.hub.notice(NoticeLevel::Warning, message);
        }
        Ok(thread)
    }

    /// Continues a saved session. The model and effort of `config` are only used if they are
    /// changed with [`Command::Configure`] afterwards; the session keeps its own.
    pub fn resume(config: ThreadConfig, id: &str) -> Result<Self, EngineError> {
        let (session, writer) = config.store.open(id)?;
        let Session {
            meta,
            messages,
            events,
            ..
        } = session;
        let opening = messages.is_empty().then(|| {
            let instructions = instructions::load(&config.home, &config.context.root);
            prompt::opening(&config.context.root, &config.context.shell, &instructions)
        });
        let hub = Hub::new(meta.id.clone(), events, writer);
        Ok(Self::spawn(config, meta, messages, opening, hub, true))
    }

    fn spawn(
        config: ThreadConfig,
        meta: SessionMeta,
        messages: Vec<Message>,
        opening: Option<String>,
        hub: Hub,
        resumed: bool,
    ) -> Self {
        let mut totals = Totals::default();
        hub.for_each(|event| {
            if let Event::UsageUpdated {
                usage, cost_usd, ..
            } = event
            {
                totals.add(*usage, *cost_usd);
            }
        });
        let shared = Arc::new(Shared {
            hub,
            inputs: Mutex::default(),
            wake: Notify::new(),
            approvals: Mutex::default(),
            turn: Mutex::default(),
            model: Mutex::new((meta.model.clone(), meta.effort)),
            totals: Mutex::new(totals),
        });
        shared.hub.emit(Event::ThreadStarted {
            cwd: config.context.root.display().to_string(),
            model: meta.model.clone(),
            effort: meta.effort,
            resumed,
        });
        let closing = CancellationToken::new();
        let worker = Worker {
            tools: offered_tools(&config.tools, &meta.tools),
            specs: meta.tools,
            system: meta.system,
            config,
            messages,
            opening,
            shared: shared.clone(),
        };
        let task = tokio::spawn(work(worker, closing.clone()));
        Thread {
            id: meta.id,
            shared,
            closing,
            task: Some(task),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn totals(&self) -> Totals {
        *self.shared.totals.lock().unwrap()
    }

    /// The model and effort of the next request.
    pub fn model(&self) -> (String, Effort) {
        self.shared.model.lock().unwrap().clone()
    }

    /// Returns the events after `after` that are still known, and a channel with all later ones.
    /// Text deltas are only sent live.
    pub fn subscribe(&self, after: u64) -> (Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>) {
        self.shared.hub.subscribe(after)
    }

    pub fn send(&self, command: Command) {
        let shared = &self.shared;
        match command {
            Command::SendMessage { text, images } => {
                let input = Input { text, images };
                shared.inputs.lock().unwrap().push_back(input);
                shared.wake.notify_one();
            }
            Command::Interrupt => {
                if let Some(turn) = &*shared.turn.lock().unwrap() {
                    turn.cancel();
                }
            }
            Command::ResolveApproval {
                approval_id,
                decision,
            } => {
                // An approval that is gone was already answered, or its turn was stopped.
                let waiting = shared.approvals.lock().unwrap().remove(&approval_id);
                if let Some(waiting) = waiting {
                    let _ = waiting.send(decision);
                }
            }
            Command::Configure { model, effort } => {
                let (model, effort) = {
                    let mut current = shared.model.lock().unwrap();
                    if let Some(model) = model {
                        current.0 = model;
                    }
                    if let Some(effort) = effort {
                        current.1 = effort;
                    }
                    current.clone()
                };
                shared.hub.emit(Event::ThreadConfigured { model, effort });
            }
            Command::Rename { name } => shared.hub.emit(Event::ThreadRenamed { name }),
        }
    }

    /// Stops the running turn and waits until everything is saved.
    pub async fn close(mut self) {
        self.closing.cancel();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.closing.cancel();
    }
}

/// The tools of a session are fixed when it starts. A resumed session leaves out the ones that this
/// version of Poney no longer has.
fn offered_tools(tools: &[Arc<dyn Tool>], specs: &[ToolSpec]) -> HashMap<String, Arc<dyn Tool>> {
    tools
        .iter()
        .map(|tool| (tool.spec().name, tool.clone()))
        .filter(|(name, _)| specs.iter().any(|spec| spec.name == *name))
        .collect()
}

async fn work(mut worker: Worker, closing: CancellationToken) {
    let shared = worker.shared.clone();
    loop {
        while shared.inputs.lock().unwrap().is_empty() {
            tokio::select! {
                () = closing.cancelled() => return,
                () = shared.wake.notified() => {}
            }
        }
        if closing.is_cancelled() {
            return;
        }
        let cancel = closing.child_token();
        *shared.turn.lock().unwrap() = Some(cancel.clone());
        let turn_id = new_id();
        shared.hub.emit(Event::TurnStarted {
            turn_id: turn_id.clone(),
        });
        let before = worker.start_turn();
        let status = match worker.run(&cancel).await {
            Ok(status) => status,
            Err(message) => {
                shared.hub.notice(NoticeLevel::Error, message.clone());
                TurnStatus::Failed { message }
            }
        };
        shared.turn.lock().unwrap().take();
        shared.approvals.lock().unwrap().clear();
        let used = worker.used_since(before);
        shared.hub.emit(Event::TurnCompleted {
            turn_id,
            status,
            usage: used.usage,
            cost_usd: used.known_cost(),
        });
    }
}

#[cfg(test)]
mod tests;

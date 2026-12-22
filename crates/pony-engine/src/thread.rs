//! A thread: one conversation, and the task that works on it.

mod hub;
mod steer;
mod turn;

use std::{
    collections::{HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex},
};

use pony_protocol::{
    Checkpoint, Command, Decision, Effort, Event, EventEnvelope, ImageData, Mode, NoticeLevel,
    TurnStatus, Usage,
    model::{Message, ToolSpec},
    new_id, now_ms,
};
use pony_providers::Provider;
use pony_store::{Session, SessionMeta, Store, StoreError};
use pony_tools::{Background, Tool, ToolContext};
use tokio::{
    sync::{Notify, mpsc::UnboundedReceiver, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Checkpoints, Gate, Memory, Skills,
    hooks::Hooks,
    instructions::{self, Instructions},
    prompt,
};
use hub::Hub;
use steer::Steer;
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
    /// Pony's own folder, for the user's instruction files.
    pub home: PathBuf,
    pub model: String,
    pub effort: Effort,
    pub tools: Vec<Arc<dyn Tool>>,
    pub context: ToolContext,
    pub gate: Arc<Gate>,
    /// `None` if the files are not saved before each turn.
    pub checkpoints: Option<Checkpoints>,
    pub hooks: Hooks,
    pub skills: Arc<Skills>,
    /// `None` if the model keeps no notes.
    pub memory: Option<Arc<Memory>>,
    pub approvals: Approvals,
    /// How long a conversation can be if the provider does not know the size of the model.
    pub context_tokens: Option<u64>,
    /// The most model requests in one turn.
    pub max_requests: Option<u32>,
    /// The most the whole session may cost.
    pub max_cost_usd: Option<f64>,
}

impl ThreadConfig {
    /// What goes in front of the first message.
    fn opening(&self, instructions: &Instructions) -> String {
        let ToolContext { root, shell, .. } = &self.context;
        let notes = self.memory.as_ref().map(|memory| memory.notes());
        let notes = notes.unwrap_or_default();
        prompt::opening(root, shell, instructions, &self.skills, &notes)
    }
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

/// Something to do between turns.
enum Job {
    Undo { conversation: bool },
    Redo,
    Compact,
}

/// What the client side and the working task share.
struct Shared {
    hub: Hub,
    inputs: Mutex<VecDeque<Input>>,
    jobs: Mutex<VecDeque<Job>>,
    gate: Arc<Gate>,
    wake: Notify,
    approvals: Mutex<HashMap<String, oneshot::Sender<Decision>>>,
    /// Cancels the turn that is running.
    turn: Mutex<Option<CancellationToken>>,
    model: Mutex<(String, Effort)>,
    totals: Mutex<Totals>,
    /// How many tokens the model can take, once that is known.
    limit: Mutex<Option<u64>>,
}

/// A handle to a thread. Dropping it stops the work.
pub struct Thread {
    id: String,
    shared: Arc<Shared>,
    background: Arc<Background>,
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
            pony_version: env!("CARGO_PKG_VERSION").into(),
        };
        let writer = config.store.create(meta.clone())?;
        let instructions = instructions::load(&config.home, &config.context.root);
        let opening = config.opening(&instructions);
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
            config.opening(&instructions)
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
        let mut history = History::default();
        let mut told = Mode::default();
        let mut used = 0;
        hub.for_each(|event| match event {
            Event::UsageUpdated {
                usage, cost_usd, ..
            } => {
                totals.add(*usage, *cost_usd);
                used = usage.context() + usage.output;
            }
            Event::ModeChanged { mode } => told = *mode,
            event => {
                if matches!(event, Event::Compacted { .. }) {
                    used = 0;
                }
                history.follow(event);
            }
        });
        let shared = Arc::new(Shared {
            hub,
            inputs: Mutex::default(),
            jobs: Mutex::default(),
            gate: config.gate.clone(),
            wake: Notify::new(),
            approvals: Mutex::default(),
            turn: Mutex::default(),
            model: Mutex::new((meta.model.clone(), meta.effort)),
            totals: Mutex::new(totals),
            limit: Mutex::default(),
        });
        shared.hub.emit(Event::ThreadStarted {
            cwd: config.context.root.display().to_string(),
            model: meta.model.clone(),
            effort: meta.effort,
            resumed,
        });
        let background = config.context.background.clone();
        let weak = Arc::downgrade(&shared);
        background.on_end(move |message| {
            if let Some(shared) = weak.upgrade() {
                shared.hub.notice(NoticeLevel::Info, message);
            }
        });
        let mode = shared.gate.mode();
        if mode != told {
            shared.hub.emit(Event::ModeChanged { mode });
        }
        let closing = CancellationToken::new();
        let worker = Worker {
            session_id: meta.id.clone(),
            tools: offered_tools(&config.tools, &meta.tools),
            specs: meta.tools,
            system: meta.system,
            config,
            steer: Steer::resume(&messages),
            messages,
            opening,
            history,
            told: Mutex::new(Some(told)),
            notes: Vec::new(),
            used,
            sized_for: String::new(),
            last_input: String::new(),
            shared: shared.clone(),
        };
        let task = tokio::spawn(work(worker, closing.clone()));
        Thread {
            id: meta.id,
            shared,
            background,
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
                        if current.0 != model {
                            *shared.limit.lock().unwrap() = None;
                        }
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
            Command::SetMode { mode } => {
                if shared.gate.mode() != mode {
                    shared.gate.set_mode(mode);
                    shared.hub.emit(Event::ModeChanged { mode });
                }
            }
            Command::Undo { conversation } => self.between_turns(Job::Undo { conversation }),
            Command::Redo => self.between_turns(Job::Redo),
            Command::Compact => self.between_turns(Job::Compact),
        }
    }

    fn between_turns(&self, job: Job) {
        let shared = &self.shared;
        let busy = shared.turn.lock().unwrap().is_some();
        if busy || !shared.inputs.lock().unwrap().is_empty() {
            let message = "Stop the current work first.";
            shared.hub.notice(NoticeLevel::Error, message);
            return;
        }
        shared.jobs.lock().unwrap().push_back(job);
        shared.wake.notify_one();
    }

    /// How many tokens the model can take. `None` until that is known.
    pub fn context_limit(&self) -> Option<u64> {
        *self.shared.limit.lock().unwrap()
    }

    /// The commands that run in the background.
    pub fn background(&self) -> &Background {
        &self.background
    }

    /// What is allowed without asking.
    pub fn mode(&self) -> Mode {
        self.shared.gate.mode()
    }

    /// Stops the running turn and waits until everything is saved.
    pub async fn close(mut self) {
        self.closing.cancel();
        self.background.stop_all();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.closing.cancel();
        self.background.stop_all();
    }
}

/// The tools of a session are fixed when it starts. A resumed session leaves out the ones that this
/// version of Pony no longer has.
fn offered_tools(tools: &[Arc<dyn Tool>], specs: &[ToolSpec]) -> HashMap<String, Arc<dyn Tool>> {
    tools
        .iter()
        .map(|tool| (tool.spec().name, tool.clone()))
        .filter(|(name, _)| specs.iter().any(|spec| spec.name == *name))
        .collect()
}

/// What can be undone and redone.
#[derive(Default)]
struct History {
    checkpoints: Vec<Checkpoint>,
    /// How many of them are from before the last summary. The conversation cannot go back there.
    summarized: usize,
    /// The files as they were before the last undo.
    undone: Option<String>,
}

impl History {
    fn follow(&mut self, event: &Event) {
        match event {
            Event::CheckpointSaved { checkpoint } => {
                self.checkpoints.push(checkpoint.clone());
                self.undone = None;
            }
            Event::Compacted { .. } => self.summarized = self.checkpoints.len(),
            Event::FilesRestored { redo: true, .. } => self.undone = None,
            Event::FilesRestored { before, .. } => {
                self.checkpoints.pop();
                self.summarized = self.summarized.min(self.checkpoints.len());
                self.undone = (!before.is_empty()).then(|| before.clone());
            }
            _ => {}
        }
    }
}

async fn work(mut worker: Worker, closing: CancellationToken) {
    let shared = worker.shared.clone();
    loop {
        while shared.inputs.lock().unwrap().is_empty() {
            let job = shared.jobs.lock().unwrap().pop_front();
            if let Some(job) = job {
                if let Job::Compact = job {
                    if worker.messages.is_empty() {
                        shared
                            .hub
                            .notice(NoticeLevel::Info, "There is nothing to summarize.");
                    } else {
                        // This takes as long as a turn, so it looks like one and can be stopped.
                        turn(&mut worker, &closing, true).await;
                    }
                } else if let Err(message) = worker.job(job).await {
                    shared.hub.notice(NoticeLevel::Error, message);
                }
                continue;
            }
            tokio::select! {
                () = closing.cancelled() => return,
                () = shared.wake.notified() => {}
            }
        }
        if closing.is_cancelled() {
            return;
        }
        turn(&mut worker, &closing, false).await;
    }
}

/// Works on what the user wrote, or summarizes the conversation.
async fn turn(worker: &mut Worker, closing: &CancellationToken, compact: bool) {
    let shared = worker.shared.clone();
    {
        let cancel = closing.child_token();
        *shared.turn.lock().unwrap() = Some(cancel.clone());
        let turn_id = new_id();
        shared.hub.emit(Event::TurnStarted {
            turn_id: turn_id.clone(),
        });
        worker.find_limit().await;
        if !compact {
            worker.checkpoint().await;
        }
        let before = worker.start_turn();
        let result = match compact {
            true => worker.compact(&cancel, false).await,
            false => worker.run(&cancel).await,
        };
        let status = match result {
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

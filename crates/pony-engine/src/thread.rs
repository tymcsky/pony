//! A thread: one conversation, and the task that works on it.

mod advice;
mod aside;
mod asker;
mod auto;
mod bring;
mod compiler;
mod context;
mod finish;
mod hub;
mod offer;
mod old;
mod own_turns;
mod pictures;
mod question;
mod repeats;
mod rethinking;
mod steer;
mod suggest;
mod transcript;
mod turn;
mod watch;

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    path::PathBuf,
    sync::{Arc, Mutex, Weak},
};

use pony_protocol::{
    AgentInfo, Approval, Command, Decision, Effort, Event, EventEnvelope, FileData, ImageData,
    ItemKind, Mode, NoticeLevel, TurnStatus, Usage,
    daemon::ContextUse,
    model::{Message, ToolSpec},
    new_id, now_ms,
};
use pony_store::{CopyMeta, Session, SessionMeta, Store, StoreError};
use pony_tools::{Background, Tool, ToolContext};
use tokio::{
    sync::{Notify, mpsc::UnboundedReceiver, oneshot},
    task::JoinHandle,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Agents, Checkpoints, CostLimits, Gate, Memory, ProjectCopy, SessionProject, Skills,
    hooks::Hooks,
    instructions::{self, Instructions},
    projects::{SAVE_ARTIFACT, news::News, tools},
    prompt,
    server::{OtherServers, Server, find_server},
    settings::{AutoSettings, ModelSettings},
    spending::Raised,
};
use aside::SideChat;
use asker::Asker;
use compiler::Compiler;
use finish::Looks;
use hub::Hub;
use offer::{Offers, describe_again};
use own_turns::OwnTurns;
use steer::Steer;
use suggest::Suggesting;
use turn::{Before, Examples, Steps, Why, Worker};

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

/// The thread that a sub-agent works for.
pub struct Parent {
    pub(crate) id: String,
    pub(crate) shared: Weak<Shared>,
}

pub struct ThreadConfig {
    /// The version of Pony, which differs for each commit. A new session notes it.
    pub version: String,
    pub server: Server,
    /// For the models that are not on `server`.
    pub other_servers: OtherServers,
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
    /// The user's settings for single models.
    pub models: BTreeMap<String, ModelSettings>,
    /// The most model requests in one turn.
    pub max_requests: Option<u32>,
    /// How calls are checked in auto mode.
    pub auto: AutoSettings,
    /// Whether the model suggests what to do next after a turn.
    pub suggestions: bool,
    /// Whether the model compares the result with the request before a turn ends.
    pub finish_check: bool,
    /// A stronger model that helps the one of the session at a few moments.
    pub advisor: Option<String>,
    /// The most the whole session may cost, with its sub-agents.
    pub cost_limits: CostLimits,
    /// `None` if the model cannot start other agents.
    pub agents: Option<Arc<Agents>>,
    /// The copy of the project that this session works in. The folder of `context` is then in it.
    pub copy: Option<Arc<ProjectCopy>>,
    /// `None` if the session does not belong to a project of the user.
    pub project: Option<SessionProject>,
    /// Set for a sub-agent.
    pub parent: Option<Parent>,
}

impl ThreadConfig {
    fn add_agent_tools(&mut self) {
        if let Some(agents) = &self.agents {
            self.tools.extend(agents.tools());
        }
    }

    /// Where a model is, and what it is called there.
    fn server<'a>(&'a self, model: &'a str) -> Result<(&'a Server, &'a str), String> {
        find_server(&self.server, &self.other_servers, &self.models, model)
    }

    /// What goes in front of the first message.
    fn opening(&self, instructions: &Instructions) -> String {
        let ToolContext { root, shell, .. } = &self.context;
        let notes = self.memory.as_ref().map(|memory| memory.notes());
        let notes = notes.unwrap_or_default();
        let project = self.copy.as_ref().map(|copy| &*copy.project);
        let about = self.about_project(&self.tools);
        prompt::opening(
            root,
            project,
            shell,
            instructions,
            &about,
            &self.skills,
            &notes,
        )
    }

    /// What the model is told about the user's project, if it has these tools.
    fn about_project(&self, tools: &[Arc<dyn Tool>]) -> String {
        let can_save = tools.iter().any(|tool| tool.spec().name == SAVE_ARTIFACT);
        let project = self.project.as_ref();
        let mut about = project.map_or(String::new(), |project| project.describe(can_save));
        if let Some(folder) = &self.context.tools {
            about.push_str(&tools::describe(folder, self.context.shell.kind));
        }
        about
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
    files: Vec<FileData>,
}

/// Something to do between turns.
enum Job {
    Undo {
        conversation: bool,
    },
    GoBack {
        turn_id: String,
        files: bool,
        conversation: bool,
    },
    Redo,
    Compact,
    BringBack,
}

/// What the client side and the working task share.
pub(crate) struct Shared {
    hub: Hub,
    /// The conversation as the model knows it, for the side chat.
    seen: Mutex<Arc<Vec<Message>>>,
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
    /// Held while the user is asked, so that sub-agents which reach a limit too wait for the answer.
    raised: tokio::sync::Mutex<Raised>,
}

impl Shared {
    pub(crate) fn emit(&self, event: Event) {
        self.hub.emit(event);
    }

    /// Lets an idle thread look for something to do.
    pub(crate) fn wake(&self) {
        self.wake.notify_one();
    }

    pub(crate) fn model(&self) -> (String, Effort) {
        self.model.lock().unwrap().clone()
    }

    /// Asks the user something that is not about a call of this thread. Whoever asks has to say that
    /// it was answered.
    pub(crate) fn ask(&self, approval: Approval) -> oneshot::Receiver<Decision> {
        let (sender, answer) = oneshot::channel();
        let mut approvals = self.approvals.lock().unwrap();
        approvals.insert(approval.id.clone(), sender);
        drop(approvals);
        self.emit(Event::ApprovalRequested { approval });
        answer
    }

    fn receive(&self, input: Input, agents: Option<&Arc<Agents>>) {
        self.inputs.lock().unwrap().push_back(input);
        if let Some(agents) = agents {
            agents.user_waits(true);
        }
        self.wake.notify_one();
    }

    fn is_busy(&self, agents: Option<&Arc<Agents>>) -> bool {
        self.turn.lock().unwrap().is_some()
            || agents.is_some_and(|agents| agents.any_active())
            || !self.inputs.lock().unwrap().is_empty()
    }

    fn add_usage(&self, usage: Usage, cost: Option<f64>) {
        self.totals.lock().unwrap().add(usage, cost);
    }
}

/// A handle to a thread. Dropping it stops the work.
pub struct Thread {
    id: String,
    shared: Arc<Shared>,
    background: Arc<Background>,
    agents: Option<Arc<Agents>>,
    aside: Arc<SideChat>,
    closing: CancellationToken,
    task: Option<JoinHandle<()>>,
}

/// A way to a thread for something that works beside it. It does not keep the thread alive.
#[derive(Clone)]
pub struct ThreadLink {
    shared: Weak<Shared>,
    agents: Option<Weak<Agents>>,
}

impl ThreadLink {
    fn agents(&self) -> Option<Arc<Agents>> {
        self.agents.as_ref().and_then(Weak::upgrade)
    }

    /// Whether neither the thread nor one of its agents works, or is about to.
    pub fn is_idle(&self) -> bool {
        let shared = self.shared.upgrade();
        shared.is_some_and(|shared| {
            !shared.is_busy(self.agents().as_ref()) && shared.jobs.lock().unwrap().is_empty()
        })
    }

    /// `None` once the thread is gone.
    pub fn mode(&self) -> Option<Mode> {
        self.shared.upgrade().map(|shared| shared.gate.mode())
    }

    /// All events from now on. `None` once the thread is gone.
    pub fn events(&self) -> Option<UnboundedReceiver<EventEnvelope>> {
        let shared = self.shared.upgrade()?;
        Some(shared.hub.subscribe(u64::MAX).1)
    }

    pub fn send_message(&self, text: String) {
        if let Some(shared) = self.shared.upgrade() {
            let images = Vec::new();
            let input = Input {
                text,
                images,
                files: Vec::new(),
            };
            shared.receive(input, self.agents().as_ref());
        }
    }
}

/// Whether the model hears of the session's project with what this event is about.
fn tells_project(event: &Event) -> bool {
    match event {
        Event::Compacted { .. } => true,
        Event::ItemCompleted { item } => matches!(item.kind, ItemKind::UserMessage { .. }),
        _ => false,
    }
}

impl Thread {
    /// Starts a new session. It must be called inside a Tokio runtime.
    pub fn start(config: ThreadConfig) -> Result<Self, EngineError> {
        Self::start_as(config, new_id())
    }

    pub(crate) fn start_as(mut config: ThreadConfig, id: String) -> Result<Self, EngineError> {
        config.add_agent_tools();
        let copy = config.copy.as_ref();
        let root = &config.context.root;
        let meta = SessionMeta {
            id,
            created_ms: now_ms(),
            cwd: copy.map_or(root, |copy| &copy.project).clone(),
            copy: copy.map(|copy| CopyMeta {
                id: copy.id.clone(),
                folder: root.clone(),
            }),
            model: config.model.clone(),
            effort: config.effort,
            system: prompt::system(config.agents.is_some()),
            tools: config.tools.iter().map(|tool| tool.spec()).collect(),
            pony_version: config.version.clone(),
            parent: config.parent.as_ref().map(|parent| parent.id.clone()),
            project: config.project.as_ref().map(|project| project.id.clone()),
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
    pub fn resume(mut config: ThreadConfig, id: &str) -> Result<Self, EngineError> {
        config.add_agent_tools();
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
        mut meta: SessionMeta,
        messages: Vec<Message>,
        opening: Option<String>,
        hub: Hub,
        resumed: bool,
    ) -> Self {
        let mut totals = Totals::default();
        let mut history = History::default();
        let mut told = Mode::default();
        // Whether the model does not know yet that the session is in another project.
        let mut moved = false;
        let mut used = 0;
        let mut agents: Vec<AgentInfo> = Vec::new();
        hub.for_each(|event| match event {
            Event::UsageUpdated {
                usage,
                cost_usd,
                aside,
                ..
            } => {
                totals.add(*usage, *cost_usd);
                if !aside {
                    used = usage.context() + usage.output;
                }
            }
            Event::ModeChanged { mode } => told = *mode,
            Event::ThreadMoved { .. } => moved = true,
            Event::AgentChanged { agent } => match agents.iter_mut().find(|a| a.id == agent.id) {
                Some(known) => known.clone_from(agent),
                None => agents.push(agent.clone()),
            },
            event => {
                // The first message and a summary come with what is known about the project.
                moved &= !tells_project(event);
                let forgets = matches!(
                    event,
                    Event::Compacted { .. }
                        | Event::FilesRestored {
                            conversation: true,
                            ..
                        }
                );
                if forgets {
                    used = 0;
                }
                history.follow(event);
            }
        });
        for agent in &agents {
            totals.add(agent.usage, Some(agent.cost_usd));
            totals.cost_incomplete |= agent.cost_incomplete;
        }
        let shared = Arc::new(Shared {
            hub,
            seen: Mutex::new(Arc::new(messages.clone())),
            inputs: Mutex::default(),
            jobs: Mutex::default(),
            gate: config.gate.clone(),
            wake: Notify::new(),
            approvals: Mutex::default(),
            turn: Mutex::default(),
            model: Mutex::new((meta.model.clone(), meta.effort)),
            totals: Mutex::new(totals),
            limit: Mutex::default(),
            raised: tokio::sync::Mutex::default(),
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
                shared.wake.notify_one();
            }
        });
        if own_turns::are_possible(&config) {
            background.starts_turns();
        }
        if let Some(own) = &config.agents {
            own.bind(&config, &meta.id, &shared, agents);
        }
        let own_agents = config.agents.clone();
        let mode = shared.gate.mode();
        if mode != told {
            shared.hub.emit(Event::ModeChanged { mode });
        }
        let closing = CancellationToken::new();
        let asker = Arc::new(Asker::new(&config));
        if resumed {
            describe_again(&mut meta.tools, &config.tools);
        }
        // The tools of a session stay the same, except for this one: a session that joined a project
        // later saves its artifacts there too.
        let mut offered = config.tools.iter().map(|tool| tool.spec());
        if let Some(spec) = offered.find(|spec| spec.name == SAVE_ARTIFACT)
            && !meta.tools.iter().any(|known| known.name == SAVE_ARTIFACT)
        {
            meta.tools.push(spec);
        }
        let tools = offered_tools(&config.tools, &meta.tools);
        let offers = Arc::new(Offers::new(meta.system, meta.tools));
        let aside = SideChat::new(asker.clone(), meta.id.clone(), offers.clone());
        let aside = Arc::new(aside);
        let mut notes = Vec::new();
        if moved && opening.is_none() {
            let offered: Vec<_> = tools.values().cloned().collect();
            let about = config.about_project(&offered);
            notes.push(match about.is_empty() {
                true => "This session no longer belongs to a project of the person. The \
                         instructions of the one before do not count any more."
                    .into(),
                false => format!(
                    "The person moved this session into a project. What was said about an \
                     earlier one no longer counts.\n{about}"
                ),
            });
        }
        let worker = Worker {
            session_id: meta.id.clone(),
            tools,
            offers,
            config,
            steer: Steer::resume(&messages),
            looks: Looks::default(),
            compiler: Compiler::default(),
            examples: Examples::default(),
            before: Before::default(),
            steps: Steps::default(),
            was_advised: false,
            messages,
            opening,
            history,
            told: Mutex::new(Some(told)),
            notes,
            news: News::default(),
            used,
            sees: None,
            sized_for: String::new(),
            last_input: String::new(),
            asker,
            checked: Mutex::default(),
            own_turns: OwnTurns::default(),
            shared: shared.clone(),
        };
        let task = tokio::spawn(work(worker, closing.clone()));
        Thread {
            id: meta.id,
            shared,
            background,
            agents: own_agents,
            aside,
            closing,
            task: Some(task),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn link(&self) -> ThreadLink {
        ThreadLink {
            shared: Arc::downgrade(&self.shared),
            agents: self.agents.as_ref().map(Arc::downgrade),
        }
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

    /// How many follow the events now.
    pub fn subscribers(&self) -> usize {
        self.shared.hub.subscribers()
    }

    pub fn send(&self, command: Command) {
        let shared = &self.shared;
        match command {
            Command::SendMessage {
                text,
                images,
                files,
            } => {
                let input = Input {
                    text,
                    images,
                    files,
                };
                shared.receive(input, self.agents.as_ref());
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
                match (waiting, &self.agents) {
                    (Some(waiting), _) => drop(waiting.send(decision)),
                    (None, Some(agents)) => agents.resolve(&approval_id, &decision),
                    (None, None) => {}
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
            Command::MarkFinding {
                item_id,
                index,
                mark,
            } => shared.hub.emit(Event::FindingMarked {
                item_id,
                index,
                mark,
            }),
            Command::SetMode { mode } => {
                if shared.gate.mode() != mode {
                    shared.gate.set_mode(mode);
                    shared.hub.emit(Event::ModeChanged { mode });
                }
            }
            Command::Undo { conversation } => self.between_turns(Job::Undo { conversation }),
            Command::GoBack {
                turn_id,
                files,
                conversation,
            } => self.between_turns(Job::GoBack {
                turn_id,
                files,
                conversation,
            }),
            Command::Redo => self.between_turns(Job::Redo),
            Command::Compact => self.between_turns(Job::Compact),
            Command::AskAside { text } => self.aside.ask(shared, text),
            Command::EndAside => self.aside.end(),
            Command::BringBack => self.between_turns(Job::BringBack),
            Command::StopBackground { id } => {
                if let Err(message) = self.background.stop(id) {
                    shared.hub.notice(NoticeLevel::Error, message);
                }
            }
            Command::MessageAgent { name, text } => {
                self.with_agents(|agents| agents.message(&name, &text));
            }
            Command::StopAgent { name } => self.with_agents(|agents| agents.stop(&name)),
        }
    }

    fn with_agents(&self, act: impl FnOnce(&Arc<Agents>) -> Result<(), String>) {
        let result = match &self.agents {
            Some(agents) => act(agents),
            None => Err("This session has no agents.".into()),
        };
        if let Err(message) = result {
            self.shared.hub.notice(NoticeLevel::Error, message);
        }
    }

    /// Marks the session as one that lists can leave out, or takes the mark away.
    pub fn archive(&self, archived: bool) {
        self.shared.hub.emit(Event::ThreadArchived { archived });
    }

    /// Puts the session into a project of the user, or takes it out. The model hears of that once
    /// the session is opened again.
    pub fn move_to(&self, project: Option<String>) {
        self.shared.hub.emit(Event::ThreadMoved { project });
    }

    /// Whether there are messages that the model has not received.
    pub(crate) fn has_input(&self) -> bool {
        !self.shared.inputs.lock().unwrap().is_empty()
    }

    /// The sub-agents of this session.
    pub fn agents(&self) -> Vec<AgentInfo> {
        self.agents
            .as_ref()
            .map(|agents| agents.list())
            .unwrap_or_default()
    }

    /// Follows the conversation of a sub-agent, like [`Thread::subscribe`]. `None` if this session
    /// has no agent with this identifier.
    pub fn subscribe_agent(
        &self,
        id: &str,
        after: u64,
    ) -> Option<(Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>)> {
        self.agents.as_ref()?.subscribe(id, after)
    }

    /// Passes on what the user does in the conversation of a sub-agent. Returns whether this
    /// session has it. The error is a message for the user.
    pub fn send_to_agent(&self, id: &str, command: Command) -> Result<bool, String> {
        let Some(agents) = &self.agents else {
            return Ok(false);
        };
        if !agents.list().iter().any(|agent| agent.id == id) {
            return Ok(false);
        }
        // All questions are in one place.
        if let Command::ResolveApproval { .. } = command {
            self.send(command);
            return Ok(true);
        }
        agents.send(id, command)
    }

    fn between_turns(&self, job: Job) {
        let shared = &self.shared;
        if shared.is_busy(self.agents.as_ref()) {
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

    /// What fills the context, if the last request and its reply had `used` tokens.
    pub fn context_use(&self, used: u64) -> ContextUse {
        let messages = self.shared.seen.lock().unwrap().clone();
        let offer = self.aside.offer();
        context::measure(
            &offer.system,
            &offer.tools,
            &messages,
            used,
            self.context_limit(),
        )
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
        self.aside.end();
        self.background.stop_all();
        if let Some(agents) = &self.agents {
            agents.close().await;
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}

impl Drop for Thread {
    fn drop(&mut self) {
        self.closing.cancel();
        self.aside.end();
        self.background.stop_all();
        if let Some(agents) = &self.agents {
            agents.cancel();
        }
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

/// A turn that the session can go back to the start of.
struct Point {
    turn_id: String,
    /// The copy of the files. `None` if there is none that can be used.
    files: Option<String>,
}

/// What can be undone and redone.
#[derive(Default)]
struct History {
    /// The turns that are still in the conversation.
    turns: Vec<Point>,
    /// How many of them have their changes in the files. The others were taken back there.
    applied: usize,
    /// The turn that started last.
    turn_id: String,
    /// The files as they were before the last undo, and `applied` at that time.
    undone: Option<(String, usize)>,
}

impl History {
    fn follow(&mut self, event: &Event) {
        match event {
            Event::TurnStarted { turn_id } => self.turn_id.clone_from(turn_id),
            Event::CheckpointSaved { checkpoint } => {
                self.turns.push(Point {
                    turn_id: self.turn_id.clone(),
                    files: checkpoint.files.clone(),
                });
                self.applied = self.turns.len();
                self.undone = None;
            }
            // Going back would also take back what came from the project, and the next time that
            // would be taken for a change of this chat.
            Event::CopyMerged { .. } => {
                for turn in &mut self.turns {
                    turn.files = None;
                }
                self.undone = None;
            }
            Event::FilesRestored { redo: true, .. } => {
                if let Some((_, applied)) = self.undone.take() {
                    self.applied = applied.min(self.turns.len());
                }
            }
            Event::FilesRestored {
                before,
                conversation,
                turn_id,
                ..
            } => {
                let last = self.applied.saturating_sub(1);
                let turn_id = turn_id.as_ref();
                let to = turn_id.map_or(Some(last), |id| self.find(id));
                let to = to.unwrap_or(last);
                if before.is_empty() {
                    self.applied = self.applied.min(to);
                } else {
                    self.undone = Some((before.clone(), self.applied));
                    self.applied = to;
                }
                if *conversation {
                    self.turns.truncate(to);
                }
            }
            _ => {}
        }
    }

    fn find(&self, turn_id: &str) -> Option<usize> {
        self.turns.iter().position(|turn| turn.turn_id == turn_id)
    }
}

async fn work(mut worker: Worker, closing: CancellationToken) {
    let shared = worker.shared.clone();
    let mut suggesting: Option<Suggesting> = None;
    loop {
        while shared.inputs.lock().unwrap().is_empty() && !worker.has_news() && !worker.goes_on() {
            let job = shared.jobs.lock().unwrap().pop_front();
            if let Some(job) = job {
                stop(&mut suggesting).await;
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
                () = closing.cancelled() => return stop(&mut suggesting).await,
                () = shared.wake.notified() => {}
            }
        }
        // The model is free again before the turn needs it.
        stop(&mut suggesting).await;
        if closing.is_cancelled() {
            return;
        }
        if turn(&mut worker, &closing, false).await {
            suggesting = worker.suggest(&closing).await;
        }
    }
}

async fn stop(suggesting: &mut Option<Suggesting>) {
    if let Some(suggesting) = suggesting.take() {
        suggesting.stop().await;
    }
}

/// Works on what the user wrote, or summarizes the conversation. Returns whether it was completed.
async fn turn(worker: &mut Worker, closing: &CancellationToken, compact: bool) -> bool {
    let shared = worker.shared.clone();
    {
        let cancel = closing.child_token();
        *shared.turn.lock().unwrap() = Some(cancel.clone());
        let turn_id = new_id();
        worker.emit(Event::TurnStarted {
            turn_id: turn_id.clone(),
        });
        worker.find_limit().await;
        if !compact {
            worker.checkpoint().await;
        }
        let before = worker.start_turn();
        let result = match compact {
            true => worker.compact(&cancel, Why::Long).await,
            false => worker.run(&cancel).await,
        };
        // Nobody waits for them any more.
        if !matches!(result, Ok(TurnStatus::Completed))
            && let Some(agents) = &worker.config.agents
        {
            agents.stop_awaited().await;
        }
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
        let completed = status == TurnStatus::Completed;
        if !compact {
            worker.end_work(completed).await;
        }
        worker.compiler.pause();
        if !completed {
            worker.own_turns.pause();
        }
        shared.hub.emit(Event::TurnCompleted {
            turn_id,
            status,
            usage: used.usage,
            cost_usd: used.known_cost(),
        });
        completed
    }
}

#[cfg(test)]
mod advisor_tests;
#[cfg(test)]
mod agent_tests;
#[cfg(test)]
mod allowed_tests;
#[cfg(test)]
mod auto_agent_tests;
#[cfg(test)]
mod auto_tests;
#[cfg(test)]
mod before_tests;
#[cfg(test)]
mod compiler_tests;
#[cfg(test)]
mod copy_tests;
#[cfg(test)]
mod examples_tests;
#[cfg(test)]
mod finish_tests;
#[cfg(test)]
mod in_chat_tests;
#[cfg(test)]
mod inside_tests;
#[cfg(test)]
mod lookup_tests;
#[cfg(test)]
mod loop_tests;
#[cfg(test)]
mod names_tests;
#[cfg(test)]
mod own_run_tests;
#[cfg(test)]
mod own_turns_tests;
#[cfg(test)]
mod project_tests;
#[cfg(test)]
mod steps_tests;
#[cfg(test)]
mod suggest_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_run_tests;

//! Sub-agents: threads that work on one task for another thread.
//!
//! A sub-agent has a conversation of its own, so what it reads does not fill the one of its parent,
//! which only gets the final answer. It follows the parent's permission mode, asks the same user,
//! and what it uses counts towards the parent's limits. It cannot start agents itself.

mod allowed;
mod changes;
mod tools;

use std::{
    collections::{BTreeMap, HashSet},
    path::PathBuf,
    sync::{
        Arc, Mutex, OnceLock, Weak,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};

use pony_protocol::{
    AgentInfo, AgentState, Command, Decision, Effort, Event, EventEnvelope, ItemKind, Mode,
    TurnStatus, Usage,
};
use pony_store::Store;
use pony_tools::{Sandbox, Shell, Tool, ToolContext, clip};
use tokio::sync::{
    OnceCell, Semaphore, SemaphorePermit,
    mpsc::{UnboundedReceiver, unbounded_channel},
    watch,
};
use tokio_util::sync::CancellationToken;

use crate::{
    Approvals, CostLimits, Gate, OtherServers, Role, Roles, Server, SessionProject, Skills, Thread,
    ThreadConfig,
    hooks::Hooks,
    lane::Place,
    projects::SAVE_ARTIFACT,
    prompt,
    server::find_server,
    settings::{AgentSettings, AutoSettings, ModelSettings},
    thread::Shared,
    worktree::{self, Worktree},
};

use changes::Copy;

pub use tools::NAMES as TOOL_NAMES;

/// How many agents one session can start.
const MAX_AGENTS: usize = 100;
/// How much of an answer the parent gets.
const MAX_ANSWER_BYTES: usize = 20_000;
/// Tools that only make sense for the thread that talks with the user.
const NOT_FOR_AGENTS: [&str; 5] = [
    "present_plan",
    "remember",
    "ask_user",
    "report_findings",
    SAVE_ARTIFACT,
];
/// Tools that an agent does not need if it may not change anything.
const FOR_CHANGES: [&str; 3] = ["edit_file", "write_file", "rename"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// Only looks.
    Explore,
    /// Can change files.
    Work,
}

impl Kind {
    fn as_str(self) -> &'static str {
        match self {
            Kind::Explore => "explore",
            Kind::Work => "work",
        }
    }
}

/// What agents take over from their parent.
struct Base {
    version: String,
    server: Server,
    other_servers: OtherServers,
    store: Store,
    home: PathBuf,
    tools: Vec<Arc<dyn Tool>>,
    root: PathBuf,
    shell: Shell,
    hidden_env: Vec<String>,
    sandbox: Option<Arc<Sandbox>>,
    /// The project's folder for downloaded tools.
    tools_folder: Option<PathBuf>,
    gate: Arc<Gate>,
    hooks: Hooks,
    skills: Arc<Skills>,
    approvals: Approvals,
    context_tokens: Option<u64>,
    models: BTreeMap<String, ModelSettings>,
    max_requests: Option<u32>,
    auto: AutoSettings,
    cost_limits: CostLimits,
    project: Option<SessionProject>,
    parent_id: String,
    parent: Weak<Shared>,
}

type Subscription = (Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>);

/// The sub-agents of one thread.
pub struct Agents {
    base: OnceLock<Base>,
    list: Mutex<Vec<Arc<Agent>>>,
    /// Limits how many work at the same time.
    places: Semaphore,
    max_running: usize,
    /// Held while an agent changes the project: by one that has no copy as long as it works, and by
    /// the others while their changes are merged.
    changing: Semaphore,
    /// Whether agents that change files get a copy of the project.
    copies: bool,
    /// The model of agents whose kind names none. `None` for the one of the parent.
    model: Option<String>,
    effort: Option<Effort>,
    /// The kinds that the user added.
    roles: Roles,
    /// Copies are made one after the other. The first one also removes old ones.
    copying: tokio::sync::Mutex<bool>,
    /// Whether the user wrote something that the parent has not seen. The parent then stops waiting.
    user_waits: watch::Sender<bool>,
    /// How many answers there were. A call that waits for one agent ends when another one is done,
    /// so that the parent can use that answer, and pass on what the others need.
    finished: watch::Sender<u64>,
    /// How many of them there were when the parent last heard who still works.
    told: AtomicU64,
    /// How long such a call still waits, because agents often finish together.
    pub(crate) grace: Duration,
    closing: CancellationToken,
}

struct Agent {
    kind: Kind,
    role: Option<Role>,
    info: Mutex<AgentInfo>,
    thread: Mutex<Option<Thread>>,
    /// Whether the thread was started or loaded.
    opened: watch::Sender<bool>,
    /// `None` if it works in the project itself.
    copy: OnceCell<Option<Copy>>,
    /// What it answered last. `None` while it is active.
    report: watch::Sender<Option<Report>>,
    /// Whether the parent knows the report.
    reported: Mutex<bool>,
    /// Stops the current work.
    stop: Mutex<CancellationToken>,
    /// Whether it was the person who stopped it.
    stopped_by_person: AtomicBool,
    /// Whether its answer does not make an idle parent work. That is so if the person gave it the
    /// work, or stopped the parent. The parent then hears about it together with the next message.
    quiet: AtomicBool,
    /// Whether the parent's turn goes on until it is done, although the call has ended.
    awaited: AtomicBool,
    /// What it was told before it began, and whether the person said it.
    early: Mutex<Vec<(String, bool)>>,
}

#[derive(Clone, Debug)]
struct Report {
    text: String,
    state: AgentState,
}

impl Agents {
    pub fn new(settings: &AgentSettings, roles: Roles) -> Self {
        Agents {
            base: OnceLock::new(),
            list: Mutex::default(),
            places: Semaphore::new(settings.max_running.max(1)),
            max_running: settings.max_running.max(1),
            changing: Semaphore::new(1),
            copies: settings.copies,
            model: settings.model.clone(),
            effort: settings.effort,
            roles,
            copying: tokio::sync::Mutex::default(),
            user_waits: watch::Sender::new(false),
            finished: watch::Sender::new(0),
            told: AtomicU64::new(0),
            // Slow machines must not change the order in tests.
            grace: Duration::from_secs(if cfg!(test) { 60 } else { 1 }),
            closing: CancellationToken::new(),
        }
    }

    /// The tools with which the parent uses its agents.
    pub(crate) fn tools(self: &Arc<Self>) -> Vec<Arc<dyn Tool>> {
        tools::all(self)
    }

    /// Connects the agents to their parent, which had `known` agents before it was resumed.
    pub(crate) fn bind(
        &self,
        config: &ThreadConfig,
        id: &str,
        parent: &Arc<Shared>,
        known: Vec<AgentInfo>,
    ) {
        let ToolContext {
            root,
            shell,
            hidden_env,
            sandbox,
            tools,
            ..
        } = &config.context;
        let for_agents = |tool: &&Arc<dyn Tool>| {
            let name = tool.spec().name;
            !NOT_FOR_AGENTS.contains(&name.as_str()) && !TOOL_NAMES.contains(&name.as_str())
        };
        let base = Base {
            version: config.version.clone(),
            server: config.server.clone(),
            other_servers: config.other_servers.clone(),
            store: config.store.clone(),
            home: config.home.clone(),
            tools: config.tools.iter().filter(for_agents).cloned().collect(),
            root: root.clone(),
            shell: shell.clone(),
            hidden_env: hidden_env.clone(),
            sandbox: sandbox.clone(),
            tools_folder: tools.clone(),
            gate: config.gate.clone(),
            hooks: config.hooks.for_agents(),
            skills: config.skills.clone(),
            approvals: config.approvals,
            context_tokens: config.context_tokens,
            models: config.models.clone(),
            max_requests: config.max_requests,
            auto: config.auto.clone(),
            cost_limits: config.cost_limits,
            project: config.project.clone(),
            parent_id: id.into(),
            parent: Arc::downgrade(parent),
        };
        let _ = self.base.set(base);
        let known = known.into_iter().map(|mut info| {
            if info.state.is_active() {
                info.state = AgentState::Stopped;
            }
            let (kind, role) = self.kind(&info.kind).unwrap_or((Kind::Explore, None));
            Arc::new(Agent::new(info, kind, role))
        });
        self.list.lock().unwrap().extend(known);
    }

    /// What the name of a kind stands for.
    fn kind(&self, name: &str) -> Option<(Kind, Option<Role>)> {
        for kind in [Kind::Explore, Kind::Work] {
            if kind.as_str() == name {
                return Some((kind, None));
            }
        }
        let role = self.roles.find(name)?;
        let kind = match role.only_reads() {
            true => Kind::Explore,
            false => Kind::Work,
        };
        Some((kind, Some(role.clone())))
    }

    fn kinds(&self) -> Vec<&str> {
        let own = [Kind::Explore, Kind::Work].map(Kind::as_str);
        let added = self.roles.all.iter().map(|role| role.name.as_str());
        own.into_iter().chain(added).collect()
    }

    fn base(&self) -> &Base {
        self.base.get().expect("agents belong to a thread")
    }

    fn emit(&self, event: Event) {
        if let Some(parent) = self.base().parent.upgrade() {
            parent.emit(event);
        }
    }

    pub fn list(&self) -> Vec<AgentInfo> {
        let list = self.list.lock().unwrap();
        list.iter().map(|agent| agent.info()).collect()
    }

    fn find(&self, name: &str) -> Result<Arc<Agent>, String> {
        let list = self.list.lock().unwrap();
        let found = list.iter().find(|agent| agent.info().name == name).cloned();
        found.ok_or_else(|| {
            let names: Vec<_> = list.iter().map(|agent| agent.info().name).collect();
            match names.is_empty() {
                true => format!("There is no agent named {name}. None was started yet."),
                false => format!(
                    "There is no agent named {name}. There are: {}.",
                    names.join(", ")
                ),
            }
        })
    }

    /// Tells the parent's calls that wait for an agent whether the user wrote something.
    pub(crate) fn user_waits(&self, waits: bool) {
        self.user_waits.send_replace(waits);
    }

    pub(crate) fn any_active(&self) -> bool {
        self.list().iter().any(|info| info.state.is_active())
    }

    /// Passes the user's answer on to the agent that asked.
    pub(crate) fn resolve(&self, approval_id: &str, decision: &Decision) {
        for agent in self.list.lock().unwrap().iter() {
            if let Some(thread) = &*agent.thread.lock().unwrap() {
                thread.send(Command::ResolveApproval {
                    approval_id: approval_id.into(),
                    decision: decision.clone(),
                });
            }
        }
    }

    /// Whether an agent has finished whose answer the parent has to go on with.
    pub(crate) fn has_news(&self) -> bool {
        let list = self.list.lock().unwrap();
        let counts = |agent: &Arc<Agent>| agent.has_news() && !agent.quiet.load(Ordering::Relaxed);
        list.iter().any(counts)
    }

    /// Whether there were agents, and none of them works any more.
    pub(crate) fn all_done(&self) -> bool {
        !self.list.lock().unwrap().is_empty() && !self.any_active()
    }

    /// How many agents work at the same time, as far as that is known.
    pub(crate) async fn at_once(&self) -> usize {
        let base = self.base();
        let model = match (&self.model, base.parent.upgrade()) {
            (Some(model), _) => model.clone(),
            (None, Some(parent)) => parent.model().0,
            (None, None) => return self.max_running,
        };
        let server = find_server(&base.server, &base.other_servers, &base.models, &model);
        let Ok((Server { provider, lane }, _)) = server else {
            return self.max_running;
        };
        lane.set_limit(provider.parallel_requests().await);
        let limit = lane.limit().unwrap_or(self.max_running);
        limit.min(self.max_running)
    }

    /// The answers of agents that finished in the background, for the parent.
    pub(crate) fn take_news(&self, max_bytes: usize) -> Vec<String> {
        let agents = self.list.lock().unwrap().clone();
        let mut news = Vec::new();
        for agent in agents.iter().filter(|agent| agent.has_news()) {
            if let Some(report) = agent.take_report() {
                let name = agent.info().name;
                let text = clip(&agent.for_parent(&report), max_bytes.min(MAX_ANSWER_BYTES));
                let by_person = agent.quiet.load(Ordering::Relaxed);
                let what = match by_person && report.state == AgentState::Done {
                    true => {
                        format!("The person gave the agent {name} more to do. This is its answer")
                    }
                    false => format!("The agent {name} is no longer working. This is its answer"),
                };
                news.push(format!("{what}, not a message from the person:\n{text}"));
            }
        }
        news
    }

    fn awaited(&self) -> Vec<Arc<Agent>> {
        let list = self.list.lock().unwrap();
        let mut agents = list.clone();
        agents.retain(|a| a.awaited.load(Ordering::Relaxed) && a.report.borrow().is_none());
        agents
    }

    /// Whether the parent's turn has to go on because of an agent that is not done.
    pub(crate) fn awaits_any(&self) -> bool {
        !self.awaited().is_empty()
    }

    /// Lets the parent's turn end before its agents are done. Their answers start a new one.
    pub(crate) fn let_go(&self) {
        for agent in self.awaited() {
            agent.awaited.store(false, Ordering::Relaxed);
        }
    }

    /// Stops the agents that a turn was waiting for.
    pub(crate) async fn stop_awaited(&self) {
        let agents = self.awaited();
        for agent in &agents {
            agent.quiet.store(true, Ordering::Relaxed);
            agent.stop.lock().unwrap().cancel();
        }
        for agent in agents {
            let _ = agent.report.subscribe().wait_for(Option::is_some).await;
        }
    }

    /// Tells the parent what to do with an answer while other agents still work. `None` if there was
    /// no answer since the last time.
    pub(crate) fn still_working(&self) -> Option<String> {
        let finished = *self.finished.borrow();
        if self.told.swap(finished, Ordering::Relaxed) == finished {
            return None;
        }
        let line = |agent: &Arc<Agent>| {
            let AgentInfo {
                name, state, task, ..
            } = agent.info();
            let state = match state {
                AgentState::Waiting => "has not begun",
                _ => "working",
            };
            format!("- {name} ({state}): {task}")
        };
        let lines: Vec<_> = self.awaited().iter().map(line).collect();
        (!lines.is_empty()).then(|| prompt::still_working(&lines.join("\n")))
    }

    /// What a summary of the parent's conversation must not lose.
    pub(crate) fn state(&self) -> String {
        let line = |info: AgentInfo| {
            let AgentInfo {
                name, state, task, ..
            } = info;
            format!("- {name} ({}): {task}\n", state.as_str())
        };
        let lines: String = self.list().into_iter().map(line).collect();
        match lines.is_empty() {
            true => lines,
            false => format!("\nYour agents:\n{lines}"),
        }
    }

    /// Starts an agent. It works until its task is done, whether or not anybody waits for it.
    fn start(self: &Arc<Self>, name: &str, kind: &str, task: &str) -> Result<Arc<Agent>, String> {
        let (does, role) = self.kind(kind).ok_or("There is no such kind of agent.")?;
        let first = prompt::agent_task(role.as_ref(), does == Kind::Explore, task);
        let agent = {
            let mut list = self.list.lock().unwrap();
            if list.iter().any(|agent| agent.info().name == name) {
                return Err(format!(
                    "There already is an agent named {name}. Choose another name, or go on with \
                     that one with message_agent."
                ));
            }
            if list.len() >= MAX_AGENTS {
                return Err(format!(
                    "This session has already started {MAX_AGENTS} agents, which is the limit."
                ));
            }
            let line = task.trim().lines().next().unwrap_or_default();
            let agent = Arc::new(Agent::new(
                AgentInfo {
                    id: pony_protocol::new_id(),
                    name: name.into(),
                    kind: kind.into(),
                    task: line.chars().take(200).collect(),
                    copy: None,
                    model: None,
                    state: AgentState::Waiting,
                    usage: Usage::default(),
                    cost_usd: 0.0,
                    cost_incomplete: false,
                },
                does,
                role,
            ));
            list.push(agent.clone());
            agent
        };
        self.begin(&agent, first, false);
        Ok(agent)
    }

    fn begin(self: &Arc<Self>, agent: &Arc<Agent>, text: String, by_person: bool) {
        let stop = self.closing.child_token();
        *agent.stop.lock().unwrap() = stop.clone();
        agent.stopped_by_person.store(false, Ordering::Relaxed);
        agent.quiet.store(by_person, Ordering::Relaxed);
        agent.awaited.store(false, Ordering::Relaxed);
        agent.early.lock().unwrap().clear();
        *agent.reported.lock().unwrap() = false;
        agent.report.send_replace(None);
        self.set_state(agent, AgentState::Waiting);
        let (agents, agent) = (self.clone(), agent.clone());
        tokio::spawn(async move {
            let report = agents.work(&agent, text, &stop).await;
            agents.set_state(&agent, report.state);
            agent.report.send_replace(Some(report));
            agents.finished.send_modify(|count| *count += 1);
            if let Some(parent) = agents.base().parent.upgrade() {
                parent.wake();
            }
        });
    }

    fn set_state(&self, agent: &Agent, state: AgentState) {
        let info = {
            let mut info = agent.info.lock().unwrap();
            info.state = state;
            info.clone()
        };
        self.emit(Event::AgentChanged { agent: info });
    }

    fn with_id(&self, id: &str) -> Option<Arc<Agent>> {
        let list = self.list.lock().unwrap();
        list.iter().find(|agent| agent.info().id == id).cloned()
    }

    /// Follows the conversation of an agent, like [`Thread::subscribe`]. `None` if there is no agent
    /// with this identifier.
    pub(crate) fn subscribe(&self, id: &str, after: u64) -> Option<Subscription> {
        let agent = self.with_id(id)?;
        if let Some(thread) = &*agent.thread.lock().unwrap() {
            return Some(thread.subscribe(after));
        }
        // It has not begun, or not since the session was loaded.
        let saved = self.base().store.read(id);
        let mut missed = saved.map_or(Vec::new(), |session| session.events);
        let last = missed.last().map_or(after, |event| event.seq.max(after));
        missed.retain(|event| event.seq > after);
        let (sender, receiver) = unbounded_channel();
        tokio::spawn(async move {
            let mut opened = agent.opened.subscribe();
            tokio::select! {
                () = sender.closed() => return,
                _ = opened.wait_for(|opened| *opened) => {}
            }
            let thread = agent
                .thread
                .lock()
                .unwrap()
                .as_ref()
                .map(|t| t.subscribe(last));
            let Some((missed, mut later)) = thread else {
                return;
            };
            for event in missed {
                let _ = sender.send(event);
            }
            while let Some(event) = later.recv().await {
                if sender.send(event).is_err() {
                    return;
                }
            }
        });
        Some((missed, receiver))
    }

    /// Passes on what the user does in the conversation of an agent. Returns whether there is one
    /// with this identifier. The error is a message for the user.
    pub(crate) fn send(self: &Arc<Self>, id: &str, command: Command) -> Result<bool, String> {
        let Some(agent) = self.with_id(id) else {
            return Ok(false);
        };
        match command {
            Command::SendMessage {
                text,
                images,
                files,
            } if images.is_empty() && files.is_empty() => {
                self.tell(&agent, &text, true)?;
            }
            Command::SendMessage { .. } => return Err("Agents cannot get attachments.".into()),
            Command::Interrupt => agent.stop_for_person(),
            _ => return Err("That is only possible in the main conversation.".into()),
        }
        Ok(true)
    }

    /// Passes on what the user tells an agent. One that is done takes up its work again.
    pub fn message(self: &Arc<Self>, name: &str, text: &str) -> Result<(), String> {
        let agent = self.find(name)?;
        self.tell(&agent, text, true)
    }

    fn tell(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        text: &str,
        by_person: bool,
    ) -> Result<(), String> {
        // While this is held, an agent that is about to finish cannot do so.
        let state = agent.info.lock().unwrap();
        match state.state {
            AgentState::Working => {
                self.pass_on(agent, text, by_person);
                Ok(())
            }
            AgentState::Waiting => {
                let mut early = agent.early.lock().unwrap();
                early.push((text.into(), by_person));
                Ok(())
            }
            _ => {
                drop(state);
                self.begin(agent, text.into(), by_person);
                Ok(())
            }
        }
    }

    /// Tells an agent something in the middle of its work.
    fn pass_on(&self, agent: &Agent, text: &str, by_person: bool) {
        let text = match by_person {
            true => text.into(),
            false => {
                let in_copy = matches!(agent.copy.get(), Some(Some(_)));
                prompt::from_lead(in_copy.then_some(&self.base().root), text)
            }
        };
        if let Some(thread) = &*agent.thread.lock().unwrap() {
            thread.send(Command::SendMessage {
                text,
                images: Vec::new(),
                files: Vec::new(),
            });
        }
    }

    pub fn stop(&self, name: &str) -> Result<(), String> {
        self.find(name)?.stop_for_person();
        Ok(())
    }

    /// The model that an agent begins with.
    fn model_for(&self, agent: &Agent, parent: &Shared) -> (String, Effort) {
        let (mut model, mut effort) = parent.model();
        let wanted = match &agent.role {
            Some(role) => role.model.as_ref().or(self.model.as_ref()),
            None => self.model.as_ref(),
        };
        effort = self.effort.unwrap_or(effort);
        if let Some(wanted) = wanted {
            model.clone_from(wanted);
            let own = ModelSettings::find(&self.base().models, wanted);
            effort = own.and_then(|own| own.effort).unwrap_or(effort);
        }
        (model, effort)
    }

    /// Waits until one more agent may work.
    async fn place(&self, agent: &Agent) -> (Option<SemaphorePermit<'_>>, Option<Place>) {
        let place = self.places.acquire().await.ok();
        (place, self.place_at_server(agent).await)
    }

    /// Waits until the agent's server has time for it. `None` if the model cannot be used, which its
    /// first request then says.
    async fn place_at_server(&self, agent: &Agent) -> Option<Place> {
        let base = self.base();
        let model = self.model_for(agent, &*base.parent.upgrade()?).0;
        let server = find_server(&base.server, &base.other_servers, &base.models, &model);
        let Server { provider, lane } = server.ok()?.0;
        lane.set_limit(provider.parallel_requests().await);
        Some(lane.work().await)
    }

    fn open(&self, agent: &Agent) -> Result<Thread, String> {
        let base = self.base();
        let parent = base.parent.upgrade().ok_or("The session is closed.")?;
        let (model, effort) = self.model_for(agent, &parent);
        let read_only = agent.kind == Kind::Explore;
        let tools = base.tools.iter().filter(|tool| {
            let name = &tool.spec().name;
            let role = agent.role.as_ref();
            role.is_none_or(|role| role.may_use(name))
                && !(read_only && FOR_CHANGES.contains(&name.as_str()))
        });
        let copy = agent.copy.get().and_then(Option::as_ref);
        let (root, sandbox) = match copy {
            Some(copy) => (&copy.files.root, &copy.sandbox),
            None => (&base.root, &base.sandbox),
        };
        let keeps = sandbox.as_ref().map(|sandbox| sandbox.keeps());
        let gate = base.gate.for_agent(read_only);
        let gate = gate
            .with_kept(keeps.unwrap_or_default())
            .with_sandbox(sandbox.is_some());
        let context = ToolContext::new(root.clone(), base.shell.clone(), base.hidden_env.clone());
        let config = ThreadConfig {
            version: base.version.clone(),
            server: base.server.clone(),
            other_servers: base.other_servers.clone(),
            store: base.store.clone(),
            home: base.home.clone(),
            model,
            effort,
            tools: tools.cloned().collect(),
            context: context
                .with_sandbox(sandbox.clone())
                .with_tools(base.tools_folder.clone()),
            gate: Arc::new(match copy {
                Some(copy) => gate.in_copy(copy.files.root.clone(), copy.is_closed()),
                None => gate,
            }),
            // The files of the parent's turn are saved, which covers these changes.
            checkpoints: None,
            hooks: base.hooks.clone(),
            skills: base.skills.clone(),
            memory: None,
            approvals: base.approvals,
            context_tokens: base.context_tokens,
            models: base.models.clone(),
            max_requests: base.max_requests,
            auto: base.auto.clone(),
            suggestions: false,
            finish_check: false,
            advisor: None,
            cost_limits: base.cost_limits,
            agents: None,
            copy: None,
            project: base.project.clone(),
            parent: Some(crate::thread::Parent {
                id: base.parent_id.clone(),
                shared: base.parent.clone(),
            }),
        };
        let id = agent.info().id;
        let thread = match base.store.read(&id) {
            Ok(_) => Thread::resume(config, &id),
            Err(_) => Thread::start_as(config, id),
        };
        let thread = thread.map_err(|error| error.to_string())?;
        // One that goes on with its work keeps its model.
        let model = thread.model().0;
        agent.info.lock().unwrap().model = (model != parent.model().0).then_some(model);
        Ok(thread)
    }

    /// One piece of work, from a message to the agent's answer.
    async fn work(&self, agent: &Agent, text: String, stop: &CancellationToken) -> Report {
        let stopped = || Report {
            text: "It was stopped before it began.".into(),
            state: AgentState::Stopped,
        };
        if agent.kind == Kind::Work && self.base().gate.mode() == Mode::Plan {
            return Report::failed("Plan mode is on, so only agents of the kind explore can work.");
        }
        let places = async {
            let copy = self.copy_for(agent).await;
            let changing = async || match (agent.kind, copy) {
                (Kind::Work, None) => Some(self.changing.acquire().await),
                _ => None,
            };
            let place = async || self.place(agent).await;
            // One that waits for the folder should not take a place. But others that have a place
            // may need the folder to merge their copies, and then the place has to come first.
            let (changing, place) = match self.copies {
                true => {
                    let place = place().await;
                    (changing().await, place)
                }
                false => (changing().await, place().await),
            };
            (changing, place, copy)
        };
        let (_changing, place, copy) = tokio::select! {
            biased;
            () = stop.cancelled() => return stopped(),
            places = places => places,
        };
        // One that has begun keeps its model.
        let is_new = !*agent.opened.borrow();
        if is_new && let Some(why) = self.refusal(agent.role.as_ref()).await {
            return Report::failed(&why);
        }
        let text = match copy {
            Some(copy) => match copy.update().await {
                Ok(()) => copy.task(&self.base().root, &text),
                Err(error) => return Report::failed(&error),
            },
            None => text,
        };
        let mut events = {
            let mut slot = agent.thread.lock().unwrap();
            if slot.is_none() {
                match self.open(agent) {
                    Ok(thread) => {
                        *slot = Some(thread);
                        agent.opened.send_replace(true);
                    }
                    Err(error) => return Report::failed(&error),
                }
            }
            let thread = slot.as_ref().expect("it was just opened");
            let (known, events) = thread.subscribe(0);
            drop(known);
            thread.send(Command::SendMessage {
                text,
                images: Vec::new(),
                files: Vec::new(),
            });
            events
        };
        {
            // From here on, messages go to its thread.
            let mut info = agent.info.lock().unwrap();
            info.state = AgentState::Working;
            for (text, by_person) in agent.early.lock().unwrap().drain(..) {
                self.pass_on(agent, &text, by_person);
            }
        }
        self.set_state(agent, AgentState::Working);
        let mut rounds = 0;
        let mut place = Some(place);
        loop {
            if place.is_none() {
                place = tokio::select! {
                    biased;
                    () = stop.cancelled() => None,
                    place = self.place(agent) => Some(place),
                };
            }
            let mut report = self.follow(agent, &mut events, stop).await;
            let more = || {
                let thread = agent.thread.lock().unwrap();
                thread.as_ref().is_some_and(Thread::has_input) && !stop.is_cancelled()
            };
            if more() {
                continue;
            }
            if let Some(copy) = copy {
                rounds += 1;
                // The user may have to agree first, and others can work until then.
                place = None;
                match self.bring_back(agent, copy, report, rounds, stop).await {
                    Ok(done) => report = done,
                    Err(conflicts) => {
                        if let Some(thread) = &*agent.thread.lock().unwrap() {
                            thread.send(Command::SendMessage {
                                text: conflicts,
                                images: Vec::new(),
                                files: Vec::new(),
                            });
                        }
                        continue;
                    }
                }
            }
            let mut info = agent.info.lock().unwrap();
            if more() {
                continue;
            }
            // From here on, a message starts new work.
            info.state = report.state;
            return report;
        }
    }

    /// Passes on what the user needs to see of an agent's work, until it is done.
    async fn follow(
        &self,
        agent: &Agent,
        events: &mut UnboundedReceiver<EventEnvelope>,
        stop: &CancellationToken,
    ) -> Report {
        let name = agent.info().name;
        let mut answer = String::new();
        let mut asked: HashSet<String> = HashSet::new();
        loop {
            let interrupt = async {
                stop.cancelled().await;
                // The turn may not have begun, so this is sent until it ends.
                tokio::time::sleep(Duration::from_millis(50)).await;
            };
            let event = tokio::select! {
                biased;
                event = events.recv() => event,
                () = interrupt => {
                    if let Some(thread) = &*agent.thread.lock().unwrap() {
                        thread.send(Command::Interrupt);
                    }
                    continue;
                }
            };
            let Some(event) = event else {
                return Report::failed("Its thread ended unexpectedly.");
            };
            match event.event {
                Event::ApprovalRequested { mut approval } => {
                    asked.insert(approval.id.clone());
                    approval.agent = Some(name.clone());
                    self.emit(Event::ApprovalRequested { approval });
                }
                Event::ApprovalResolved {
                    approval_id,
                    decision,
                } => {
                    asked.remove(&approval_id);
                    self.emit(Event::ApprovalResolved {
                        approval_id,
                        decision,
                    });
                }
                Event::UsageUpdated {
                    usage, cost_usd, ..
                } => {
                    let mut info = agent.info.lock().unwrap();
                    info.usage += usage;
                    info.cost_usd += cost_usd.unwrap_or(0.0);
                    info.cost_incomplete |= cost_usd.is_none();
                }
                Event::Activity { message } => self.emit(Event::AgentActivity {
                    name: name.clone(),
                    message,
                }),
                Event::ItemStarted { item } | Event::ItemCompleted { item } => {
                    let message = match item.kind {
                        ItemKind::AgentMessage { text } if text.is_empty() => "Answering".into(),
                        ItemKind::AgentMessage { text } => {
                            answer = text;
                            continue;
                        }
                        ItemKind::ToolCall { title, tool, .. } if title.is_empty() => tool,
                        ItemKind::ToolCall { title, .. } => title,
                        ItemKind::Reasoning { .. } => "Thinking".into(),
                        ItemKind::UserMessage { .. } => {
                            // An answer from before is not the answer to this.
                            answer.clear();
                            continue;
                        }
                    };
                    let name = name.clone();
                    self.emit(Event::AgentActivity { name, message });
                }
                Event::TurnCompleted { status, .. } => {
                    for approval_id in asked.drain() {
                        self.emit(Event::ApprovalResolved {
                            approval_id,
                            decision: Decision::Deny { reason: None },
                        });
                    }
                    let (text, state) = match status {
                        TurnStatus::Completed => (answer, AgentState::Done),
                        TurnStatus::Interrupted => (answer, AgentState::Stopped),
                        TurnStatus::Failed { message } => {
                            let said = match answer.is_empty() {
                                true => String::new(),
                                false => format!("\nThe last thing it said:\n{answer}"),
                            };
                            (format!("{message}{said}"), AgentState::Failed)
                        }
                    };
                    return Report { text, state };
                }
                _ => {}
            }
        }
    }

    /// Stops all agents and waits until everything is saved.
    pub(crate) async fn close(&self) {
        self.closing.cancel();
        let agents = self.list.lock().unwrap().clone();
        for agent in agents {
            let mut report = agent.report.subscribe();
            let ended = report.wait_for(Option::is_some);
            let _ = tokio::time::timeout(Duration::from_secs(10), ended).await;
            let thread = agent.thread.lock().unwrap().take();
            if let Some(thread) = thread {
                Box::pin(thread.close()).await;
            }
            if let Some(Some(copy)) = agent.copy.get() {
                copy.files.close().await;
            }
        }
    }

    /// Stops all agents without waiting.
    pub(crate) fn cancel(&self) {
        self.closing.cancel();
    }
}

impl Agent {
    fn new(info: AgentInfo, kind: Kind, role: Option<Role>) -> Self {
        let report = (!matches!(info.state, AgentState::Waiting)).then(|| Report {
            text: String::new(),
            state: info.state,
        });
        Agent {
            kind,
            role,
            info: Mutex::new(info),
            thread: Mutex::default(),
            opened: watch::Sender::new(false),
            copy: OnceCell::new(),
            report: watch::Sender::new(report),
            reported: Mutex::new(true),
            stop: Mutex::default(),
            stopped_by_person: AtomicBool::new(false),
            quiet: AtomicBool::new(false),
            awaited: AtomicBool::new(false),
            early: Mutex::default(),
        }
    }

    fn info(&self) -> AgentInfo {
        self.info.lock().unwrap().clone()
    }

    fn stop_for_person(&self) {
        if self.info().state.is_active() {
            self.stopped_by_person.store(true, Ordering::Relaxed);
        }
        self.stop.lock().unwrap().cancel();
    }

    fn has_news(&self) -> bool {
        !*self.reported.lock().unwrap() && self.report.borrow().is_some()
    }

    /// Returns the answer for the parent, which gets it only once.
    fn take_report(&self) -> Option<Report> {
        let mut reported = self.reported.lock().unwrap();
        let report = self.report.borrow().clone();
        *reported |= report.is_some();
        report
    }
}

impl Report {
    fn failed(message: &str) -> Self {
        Report {
            text: message.into(),
            state: AgentState::Failed,
        }
    }
}

impl Agent {
    /// The report as the parent gets it.
    fn for_parent(&self, report: &Report) -> String {
        let text = match report.text.trim() {
            "" => "(It gave no answer.)",
            text => text,
        };
        match report.state {
            AgentState::Failed => format!("[It failed.] {text}"),
            AgentState::Stopped if self.stopped_by_person.load(Ordering::Relaxed) => format!(
                "[The person stopped this agent. Do not start it or its task again unless they \
                 ask. Go on with the rest, and say what is missing without it.] {text}"
            ),
            AgentState::Stopped => format!(
                "[It was stopped together with your turn. You can use agents again for what the \
                 person asks next.] {text}"
            ),
            _ => text.into(),
        }
    }
}

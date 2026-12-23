//! The background process: it holds sessions for all clients, so that they outlive a terminal.

mod projects;
mod schedule;
mod search;
mod times;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{Arc, Mutex, OnceLock, Weak},
    time::Duration,
};

use async_trait::async_trait;
use clap::Subcommand;
use pony_daemon::{Client, Listener, Service, build_of, serve};
use pony_engine::{
    Approvals, ProjectCopy, Projects, Roles, Settings, SettingsFile, Skills, Thread,
    settings::{self, ModelSettings},
};
use pony_local::LocalServers;
use pony_phone::Host;
use pony_protocol::{
    Effort, Event, EventEnvelope,
    daemon::{
        BackgroundCommand, CommandOutput, ModelChoice, PROTOCOL, Project, ProjectInfo, Request,
        SessionInfo, SessionState, SkillChoice, Welcome,
    },
};
use pony_providers::MODELS;
use pony_pulls::Pulls;
use pony_store::{KnownInfos, Store};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc::UnboundedReceiver};

use crate::{
    Options, auth, config, models,
    phones::{self, ForPhones},
    pulls,
    setup::{self, Folders, Lanes, Session},
};

pub use schedule::has_tasks;
pub use times::describe as describe_time;

/// How long the process stays when nobody uses it.
const IDLE: Duration = Duration::from_secs(15 * 60);

const NOT_OPEN: &str = "This session is not open.";
const JUST_CLOSED: &str = "This session was just closed.";

#[derive(Subcommand)]
pub enum Action {
    /// Show whether it runs, and its sessions
    Status,
    /// Stop it, with everything that it works on. The sessions stay saved
    Stop,
    /// Be the background process
    #[command(hide = true)]
    Run,
}

pub async fn run(folders: &Folders, action: &Action) -> anyhow::Result<ExitCode> {
    match action {
        Action::Status => status(&folders.home).await,
        Action::Stop => match Client::stop(&folders.home).await {
            Ok(true) => println!("Stopped the background process."),
            Ok(false) => println!("The background process does not run."),
            Err(message) => anyhow::bail!(message),
        },
        Action::Run => {
            // Another one may have been faster.
            if let Some(listener) = Listener::open(&folders.home)? {
                let service = Arc::new(Daemon::new(folders.home.clone())?);
                let _ = service.own.set(Arc::downgrade(&service));
                // Finding the way into the network must not hold up the clients here.
                let phones = service.clone();
                tokio::spawn(async move { phones.phones.start(ForPhones::of(&phones)).await });
                let old = service.clone();
                // Those that cannot be moved, such as one that is open in a terminal, stay in the
                // list under their folder until the next start.
                tokio::spawn(async move { old.bring_home().await });
                tokio::spawn(schedule::run(Arc::downgrade(&service)));
                serve(listener, service, IDLE).await?;
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

async fn status(home: &Path) {
    let (client, welcome, _incoming) = match Client::connect_running(home, "status").await {
        Ok(connection) => connection,
        Err(error) => return println!("Not connected: {error}."),
    };
    println!(
        "Runs as process {}, version {}, from {}",
        welcome.pid,
        welcome.version,
        welcome.program.display()
    );
    let sessions = client.list(None).await.unwrap_or_default();
    for session in sessions.iter().filter(|session| session.loaded) {
        let state = match session.state {
            SessionState::Idle => "idle",
            SessionState::Working => "working",
            SessionState::NeedsYou => "needs you",
        };
        let title = session.name.as_ref().unwrap_or(&session.preview);
        let title = crate::text::printable(title);
        println!("  {state:<9}  {title}  ({})", session.cwd.display());
    }
}

pub struct Daemon {
    home: PathBuf,
    store: Store,
    program: PathBuf,
    /// Taken at the start, because an update replaces the file.
    build: String,
    loaded: Mutex<HashMap<String, Arc<Loaded>>>,
    /// Held while a session is loaded or unloaded, so that this happens only once.
    loading: tokio::sync::Mutex<()>,
    known: Mutex<KnownInfos>,
    lanes: Lanes,
    local: LocalServers,
    search: Arc<search::SearchServer>,
    changes: broadcast::Sender<SessionInfo>,
    /// Held while the settings file is changed.
    changing_settings: Mutex<()>,
    phones: Host,
    schedule: schedule::Schedule,
    /// Itself, for the phones that connect later.
    own: OnceLock<Weak<Daemon>>,
}

struct Loaded {
    session: Session,
    /// Of the settings that it started with.
    settings_mark: u64,
    /// `None` once it is closed.
    thread: Mutex<Option<Thread>>,
    info: Mutex<SessionInfo>,
    /// Set right after the start.
    pulls: OnceLock<Pulls>,
}

impl Loaded {
    /// What the session looks like now.
    fn info(&self) -> SessionInfo {
        let mut info = self.info.lock().unwrap().clone();
        if let Some(thread) = &*self.thread.lock().unwrap() {
            let totals = thread.totals();
            (info.model, info.effort) = thread.model();
            info.mode = thread.mode();
            info.usage = totals.usage;
            info.cost_usd = totals.cost_usd;
            info.cost_incomplete = totals.cost_incomplete;
            info.context_limit = thread.context_limit();
            info.agents = thread.agents();
            let commands = thread.background().list().into_iter();
            let commands = commands.map(|job| BackgroundCommand {
                id: job.id,
                title: job.title,
                end: job.end,
            });
            info.background = commands.collect();
            info.github = self.pulls.get().and_then(Pulls::status);
        }
        info
    }

    fn is_busy(&self) -> bool {
        let info = self.info();
        info.state != SessionState::Idle
            || info.agents.iter().any(|agent| agent.state.is_active())
            || info.background.iter().any(|command| command.end.is_none())
    }
}

fn text(error: impl std::fmt::Display) -> String {
    format!("{error:#}")
}

impl Daemon {
    pub fn new(home: PathBuf) -> anyhow::Result<Self> {
        let program = std::env::current_exe()?;
        let local = models::servers(&home);
        Ok(Daemon {
            store: Store::new(home.join("sessions")),
            phones: phones::host(&home),
            schedule: schedule::Schedule::new(&home),
            search: Arc::new(search::SearchServer::new(&home)),
            own: OnceLock::new(),
            home,
            build: build_of(&program),
            program,
            loaded: Mutex::default(),
            loading: tokio::sync::Mutex::default(),
            known: Mutex::default(),
            lanes: Lanes::default(),
            local,
            changes: broadcast::channel(256).0,
            changing_settings: Mutex::default(),
        })
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    fn find(&self, id: &str) -> Result<Arc<Loaded>, String> {
        let loaded = self.loaded.lock().unwrap().get(id).cloned();
        loaded.ok_or_else(|| NOT_OPEN.into())
    }

    fn all(&self) -> Vec<Arc<Loaded>> {
        self.loaded.lock().unwrap().values().cloned().collect()
    }

    pub fn list(&self, cwd: Option<PathBuf>) -> Result<Vec<SessionInfo>, String> {
        let cwd = cwd.map(|cwd| setup::folder(&cwd).unwrap_or(cwd));
        let mut infos = {
            let mut known = self.known.lock().unwrap();
            self.store.infos(&mut known).map_err(text)?
        };
        let loaded = self.loaded.lock().unwrap().clone();
        for info in &mut infos {
            if let Some(loaded) = loaded.get(&info.session_id) {
                *info = loaded.info();
            }
        }
        infos.retain(|info| cwd.as_ref().is_none_or(|cwd| info.cwd == *cwd));
        infos.sort_by_key(|info| std::cmp::Reverse(info.updated_ms));
        Ok(infos)
    }

    async fn load(&self, cwd: PathBuf, options: Options) -> Result<SessionInfo, String> {
        let folders = Folders {
            home: self.home.clone(),
            root: setup::folder(&cwd).map_err(text)?,
        };
        let settings_mark = setup::settings_mark(&folders);
        let session = Session::prepare(folders, options, &self.lanes).await;
        let session = session.map_err(text)?;
        let thread = session.start(Approvals::Ask).map_err(text)?;
        let id = thread.id().to_owned();
        let (history, events) = thread.subscribe(0);
        let saved = self.store.read(&id).map_err(text)?;
        let mut info = pony_store::info(&saved);
        info.loaded = true;
        let last = history.last().map_or(0, |event| event.seq);
        let loaded = Arc::new(Loaded {
            session,
            settings_mark,
            thread: Mutex::new(Some(thread)),
            info: Mutex::new(info),
            pulls: OnceLock::new(),
        });
        if let Some(thread) = &*loaded.thread.lock().unwrap() {
            let (session, changes) = (Arc::downgrade(&loaded), self.changes.clone());
            // The status says what happened, so the clients need no more than that.
            let tell = move |_| {
                if let Some(loaded) = session.upgrade()
                    && loaded.thread.lock().unwrap().is_some()
                {
                    let _ = changes.send(loaded.info());
                }
            };
            let pulls = pulls::of(thread, loaded.session.root(), tell);
            let _ = loaded.pulls.set(pulls);
        }
        self.loaded.lock().unwrap().insert(id, loaded.clone());
        tokio::spawn(follow(loaded.clone(), events, last, self.changes.clone()));
        let info = loaded.info();
        let _ = self.changes.send(info.clone());
        Ok(info)
    }

    async fn open(&self, id: &str) -> Result<SessionInfo, String> {
        let _loading = self.loading.lock().await;
        let mut follow = None;
        if let Ok(loaded) = self.find(id) {
            let is_old = setup::settings_mark(&loaded.session.folders) != loaded.settings_mark
                || self.has_moved(&loaded);
            if !is_old || loaded.is_busy() {
                return Ok(loaded.info());
            }
            // It gets the settings as they are now.
            follow = loaded.pulls.get().and_then(Pulls::status);
            self.unload_now(id).await;
        }
        let saved = self.store.read(id).map_err(text)?;
        let options = Options {
            // The user left it in this mode, and sees it.
            mode: Some(pony_store::info(&saved).mode),
            resume: Some(saved.meta.id.clone()),
            ..Options::default()
        };
        let info = self.load(saved.meta.cwd, options).await?;
        if let Some(status) = follow.filter(|status| status.fix || status.merge) {
            let loaded = self.find(id)?;
            // This asks GitHub, and the client does not have to wait for that.
            tokio::spawn(async move {
                if let Some(pulls) = loaded.pulls.get() {
                    let _ = pulls.follow(Some(status.fix), Some(status.merge)).await;
                }
            });
        }
        Ok(info)
    }

    /// Whether a session is in another project now than when it was loaded. That can also be a new
    /// one that took the place of the one that Pony had made.
    fn has_moved(&self, loaded: &Loaded) -> bool {
        let now = loaded.info().project;
        let now = now.and_then(|id| Projects::new(&self.home).find(&id).ok());
        let mark = |project: &Project| (project.id.clone(), project.created_ms);
        now.as_ref().map(mark) != loaded.session.project.as_ref().map(mark)
    }

    /// Looks at the pull request of a session, and changes what Pony does about it.
    async fn pull(
        &self,
        id: &str,
        change: Option<(Option<bool>, Option<bool>)>,
    ) -> Result<Value, String> {
        let loaded = self.find(id)?;
        let pulls = loaded.pulls.get().ok_or(NOT_OPEN)?;
        let status = match change {
            None => pulls.look().await?,
            Some((fix, merge)) => pulls.follow(fix, merge).await?,
        };
        Ok(json!(status))
    }

    async fn unload(&self, id: &str) -> Result<(), String> {
        let _loading = self.loading.lock().await;
        self.unload_now(id).await;
        Ok(())
    }

    /// Whoever calls this holds `loading`.
    async fn unload_now(&self, id: &str) {
        // A session that was closed already is what the client wants.
        let Ok(loaded) = self.find(id) else {
            return;
        };
        let thread = loaded.thread.lock().unwrap().take();
        if let Some(thread) = thread {
            thread.close().await;
        }
        loaded.session.mcp.close().await;
        self.loaded.lock().unwrap().remove(id);
        let mut info = loaded.info();
        info.loaded = false;
        info.state = SessionState::Idle;
        info.background.clear();
        let _ = self.changes.send(info);
    }

    async fn archive(&self, id: &str, archived: bool) -> Result<(), String> {
        if let Ok(loaded) = self.find(id) {
            if let Some(thread) = &*loaded.thread.lock().unwrap() {
                thread.archive(archived);
            }
            // Nobody would expect a merge from a session that was put away.
            if let Some(pulls) = loaded.pulls.get().filter(|_| archived) {
                pulls.follow(Some(false), Some(false)).await?;
            }
            // Its files can only go away once nothing uses them.
            if !archived || loaded.session.copy.is_none() || loaded.is_busy() {
                return Ok(());
            }
            self.unload(id).await?;
        } else {
            self.store.archive(id, archived).map_err(text)?;
        }
        let saved = self.store.read(id).map_err(text)?;
        let info = pony_store::info(&saved);
        let _ = self.changes.send(info.clone());
        if let (true, Some(folder), Some(copy)) = (archived, &info.copy, &saved.meta.copy)
            && folder.is_dir()
            && !setup::is_copy_needed(&self.list(None)?, id, folder)
            && let Ok(root) = setup::folder(&info.cwd)
            && let Ok(copy) = ProjectCopy::open(&self.home, &root, &copy.id).await
        {
            // It stays if it has changes that the project does not have.
            copy.files.close().await;
        }
        Ok(())
    }

    fn project(&self, cwd: &Path) -> Result<ProjectInfo, String> {
        let folders = Folders {
            home: self.home.clone(),
            root: setup::folder(cwd).map_err(text)?,
        };
        let mut settings = Settings::load(&folders.home, &folders.root).map_err(text)?;
        let user = dirs::home_dir();
        let mut skills = Skills::load(&folders.home, user.as_deref(), &folders.root);
        let mut warnings = std::mem::take(&mut settings.warnings);
        warnings.append(&mut skills.warnings);
        let sandbox = match settings.sandbox.enabled {
            false => None,
            true => match setup::open_sandbox(&folders, &settings, &skills, None) {
                Ok(sandbox) => Some(sandbox),
                Err(reason) => {
                    warnings.push(format!("Commands run without a sandbox: {reason}."));
                    None
                }
            },
        };
        let has_claude =
            settings.provider == settings::Api::Anthropic && settings.base_url.is_none();
        // Another provider's models are not known, except for the one in the settings.
        let mut ids: Vec<String> = match has_claude {
            true => MODELS.iter().map(|model| model.id.into()).collect(),
            false => Vec::new(),
        };
        let model = settings.model.or_else(|| ids.first().cloned());
        if let Some(model) = &model
            && !ids.contains(model)
        {
            ids.insert(0, model.clone());
        }
        let own = model
            .as_deref()
            .and_then(|model| ModelSettings::find(&settings.models, model));
        let effort = own.and_then(|own| own.effort).or(settings.effort);
        for name in settings.models.into_keys() {
            if !ids.contains(&name) {
                ids.push(name);
            }
        }
        let models = ids.into_iter().map(|id| ModelChoice {
            name: id.clone(),
            id,
            efforts: Effort::ALL.to_vec(),
        });
        Ok(ProjectInfo {
            model,
            effort: effort.unwrap_or_default(),
            models: models.collect(),
            skills: skills
                .all
                .iter()
                .map(|skill| SkillChoice {
                    name: skill.name.clone(),
                    description: skill.description.clone(),
                })
                .collect(),
            trusted: settings::is_trusted(&folders.home, &folders.root).map_err(text)?,
            sandboxed: sandbox.is_some(),
            network_blocked: sandbox.is_some_and(|sandbox| sandbox.blocks_network()),
            warnings,
            cwd: folders.root,
        })
    }
}

/// The settings and what belongs to them.
impl Daemon {
    fn folders(&self) -> Folders {
        Folders {
            home: self.home.clone(),
            root: self.home.clone(),
        }
    }

    fn settings(&self) -> Result<Settings, String> {
        config::of_user(&self.home).map_err(text)
    }

    /// Changes the settings file, if it is still the one that the client has seen.
    fn change_settings(
        &self,
        version: &str,
        change: impl FnOnce(&mut SettingsFile) -> Result<(), settings::SettingsError>,
    ) -> Result<Value, String> {
        let _changing = self.changing_settings.lock().unwrap();
        let mut file = SettingsFile::read(&self.home).map_err(text)?;
        if file.version() != version {
            return Err("The settings file was changed elsewhere in the meantime.".into());
        }
        change(&mut file).map_err(text)?;
        Ok(json!(file.info()))
    }

    fn agent_files(&self, cwd: Option<&Path>) -> Result<Value, String> {
        let root = cwd.map(setup::folder).transpose().map_err(text)?;
        let root = root.as_ref().unwrap_or(&self.home);
        let roles = Roles::load(&self.home, dirs::home_dir().as_deref(), root);
        Ok(json!(roles.files(&self.home)))
    }

    async fn settings_call(&self, request: Request) -> Result<Value, String> {
        Ok(match request {
            Request::ReadSettings {} => json!(SettingsFile::read(&self.home).map_err(text)?.info()),
            Request::ChangeSettings { version, changes } => {
                self.change_settings(&version, |file| file.change(&changes))?
            }
            Request::WriteSettings { version, text: new } => {
                self.change_settings(&version, |file| file.write(new))?
            }
            Request::Keys {} => json!(auth::keys(&self.settings()?)),
            Request::SaveKey { service, key } => {
                auth::change_key(&service, key.as_deref()).map_err(text)?;
                json!(auth::keys(&self.settings()?))
            }
            Request::CheckServer {
                provider,
                base_url,
                api_key_env,
                key,
            } => {
                let api = match provider.as_deref() {
                    Some("openai") => settings::Api::OpenAi,
                    _ => settings::Api::Anthropic,
                };
                let url = base_url.as_deref();
                let key = match key {
                    Some(key) => Some(key),
                    None => auth::key_for(api, url, api_key_env.as_deref()).map_err(text)?,
                };
                let is_openai = api == settings::Api::OpenAi;
                json!(pony_providers::describe(is_openai, url, key.as_deref()).await?)
            }
            Request::CheckMcp { name } => {
                json!(
                    setup::check_mcp(&self.folders(), &name)
                        .await
                        .map_err(text)?
                )
            }
            Request::McpSignIn { name } => {
                let done = setup::mcp_sign_in(&self.folders(), &name, |_| {}).await;
                done.map(|_| Value::Null).map_err(text)?
            }
            Request::McpSignOut { name } => {
                json!(setup::mcp_sign_out(&self.folders(), &name).map_err(text)?)
            }
            Request::Agents { cwd } => self.agent_files(cwd.as_deref())?,
            Request::SaveAgent { file, agent } => {
                pony_engine::save_agent(&self.home, file.as_deref(), &agent)?;
                self.agent_files(None)?
            }
            Request::DeleteAgent { file } => {
                pony_engine::delete_agent(&self.home, &file)?;
                self.agent_files(None)?
            }
            Request::LocalStatus {} => json!(models::status(&self.local, &self.settings()?).await),
            Request::LocalStart { name } => {
                let settings = self.settings()?;
                let model = models::find(&settings, &name)?;
                let hidden = setup::hidden_variables(&settings);
                json!(self.local.start(&model, &hidden).await?)
            }
            Request::LocalStop { name } => {
                let model = models::find(&self.settings()?, &name)?;
                json!(self.local.stop(&model).await?)
            }
            Request::LocalLog { name } => json!(self.local.log(&name)),
            Request::LocalFiles {} => {
                let settings = self.settings()?;
                let servers = settings
                    .models
                    .values()
                    .filter_map(|own| own.server.as_ref());
                json!(pony_local::model_files(&pony_local::model_folders(servers)))
            }
            Request::LocalReadCommand { script, text } => {
                json!(config::read_command(script.as_ref(), &text)?)
            }
            _ => return Err("This is not about the settings.".into()),
        })
    }
}

impl Daemon {
    async fn phones_call(&self, request: Request) -> Result<Value, String> {
        match request {
            Request::EnablePhones { enabled } => {
                let own = self.own.get().and_then(Weak::upgrade);
                let own = own.ok_or("The background process is about to end.")?;
                self.phones.enable(enabled, ForPhones::of(&own)).await?;
            }
            Request::RemovePhone { id } => self.phones.remove(&id).await?,
            Request::PairPhone {} => return Ok(json!(self.phones.pair().await?)),
            _ => {}
        }
        Ok(json!(self.phones.status().await))
    }
}

/// Keeps what the list shows about a session up to date, until the session is closed.
async fn follow(
    loaded: Arc<Loaded>,
    mut events: UnboundedReceiver<EventEnvelope>,
    last: u64,
    changes: broadcast::Sender<SessionInfo>,
) {
    let mut questions = HashSet::new();
    let mut works = false;
    while let Some(envelope) = events.recv().await {
        if envelope.seq <= last {
            continue;
        }
        match &envelope.event {
            Event::TurnStarted { .. } => works = true,
            Event::TurnCompleted { .. } => {
                works = false;
                // The questions of agents in the background stay open.
                questions.retain(|(_, of_agent)| *of_agent);
                // The agent may have pushed something, or opened a pull request.
                if let Some(pulls) = loaded.pulls.get() {
                    pulls.look_soon();
                }
            }
            Event::ApprovalRequested { approval } => {
                questions.insert((approval.id.clone(), approval.agent.is_some()));
            }
            Event::ApprovalResolved { approval_id, .. } => {
                questions.retain(|(id, _)| id != approval_id);
            }
            _ => {}
        }
        if !envelope.event.is_durable() {
            continue;
        }
        let state = match (questions.is_empty(), works) {
            (false, _) => SessionState::NeedsYou,
            (true, true) => SessionState::Working,
            (true, false) => SessionState::Idle,
        };
        {
            let mut info = loaded.info.lock().unwrap();
            pony_store::follow(&mut info, &envelope);
            info.state = state;
        }
        // The thread counts what was used, and this must not hide a later change.
        let shows = !matches!(
            envelope.event,
            Event::ItemStarted { .. } | Event::CheckpointSaved { .. }
        );
        if shows && loaded.thread.lock().unwrap().is_some() {
            let _ = changes.send(loaded.info());
        }
    }
}

#[async_trait]
impl Service for Daemon {
    async fn welcome(&self) -> Welcome {
        let loaded = self.loaded.lock().unwrap().clone();
        Welcome {
            protocol: PROTOCOL,
            version: crate::VERSION.into(),
            program: self.program.clone(),
            build: self.build.clone(),
            pid: std::process::id(),
            busy: loaded.values().any(|loaded| loaded.is_busy()),
        }
    }

    async fn call(&self, request: Request) -> Result<Value, String> {
        Ok(match request {
            Request::List { cwd } => json!(self.list(cwd)?),
            Request::Start {
                cwd,
                model,
                effort,
                mode,
                copy,
                project,
            } => {
                let options = Options {
                    // The client chose the folder.
                    cwd: Some(cwd.clone()),
                    project,
                    model,
                    effort,
                    mode,
                    copy,
                    ..Options::default()
                };
                json!(self.load(cwd, options).await?)
            }
            Request::Open { session_id } => json!(self.open(&session_id).await?),
            Request::Send {
                session_id,
                command,
            } => {
                if let Ok(loaded) = self.find(&session_id) {
                    let thread = loaded.thread.lock().unwrap();
                    let thread = thread.as_ref().ok_or(JUST_CLOSED)?;
                    thread.send(command);
                    return Ok(Value::Null);
                }
                for loaded in self.all() {
                    if let Some(thread) = &*loaded.thread.lock().unwrap()
                        && thread.send_to_agent(&session_id, command.clone())?
                    {
                        return Ok(Value::Null);
                    }
                }
                return Err(NOT_OPEN.into());
            }
            Request::Output {
                session_id,
                id,
                seen,
            } => {
                let loaded = self.find(&session_id)?;
                let thread = loaded.thread.lock().unwrap();
                let thread = thread.as_ref().ok_or(JUST_CLOSED)?;
                let output = thread.background().output(id)?;
                json!(CommandOutput {
                    text: (seen != Some(output.printed)).then_some(output.text),
                    printed: output.printed,
                    is_cut: output.is_cut,
                    end: output.end,
                })
            }
            Request::Context { session_id } => {
                let loaded = self.find(&session_id)?;
                let used = loaded.info().context_tokens;
                let thread = loaded.thread.lock().unwrap();
                json!(thread.as_ref().ok_or(JUST_CLOSED)?.context_use(used))
            }
            Request::Branch { session_id, name } => {
                let id = self.store.branch(&session_id, name.as_deref());
                json!(self.open(&id.map_err(text)?).await?)
            }
            Request::Archive {
                session_id,
                archived,
            } => {
                self.archive(&session_id, archived).await?;
                if !archived {
                    self.bring_home().await?;
                }
                Value::Null
            }
            Request::LookAtPull { session_id } => self.pull(&session_id, None).await?,
            Request::FollowPull {
                session_id,
                fix,
                merge,
            } => self.pull(&session_id, Some((fix, merge))).await?,
            Request::Close { session_id } => json!(self.unload(&session_id).await?),
            Request::Project { cwd } => json!(self.project(&cwd)?),
            Request::Trust { cwd, trusted } => {
                let root = setup::folder(&cwd).map_err(text)?;
                json!(settings::set_trusted(&self.home, &root, trusted).map_err(text)?)
            }
            Request::Hello { .. }
            | Request::Subscribe { .. }
            | Request::Unsubscribe { .. }
            | Request::Shutdown {} => {
                return Err("This is about the connection.".into());
            }
            Request::Phones {}
            | Request::EnablePhones { .. }
            | Request::PairPhone {}
            | Request::RemovePhone { .. } => self.phones_call(request).await?,
            Request::Projects {}
            | Request::SaveProject { .. }
            | Request::DeleteProject { .. }
            | Request::AddProjectFile { .. }
            | Request::DeleteProjectFile { .. }
            | Request::Move { .. } => self.projects_call(request).await?,
            Request::Schedule {}
            | Request::SaveTask { .. }
            | Request::EnableTask { .. }
            | Request::RunTask { .. }
            | Request::DeleteTask { .. } => self.schedule_call(request).await?,
            Request::Changes { .. }
            | Request::ListFolder { .. }
            | Request::ReadFile { .. }
            | Request::FindFiles { .. } => {
                // These wait for the disk.
                let work = tokio::task::spawn_blocking(move || phones::look(request));
                work.await.map_err(text)??
            }
            request => self.settings_call(request).await?,
        })
    }

    async fn subscribe(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<(Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>), String> {
        if let Ok(loaded) = self.find(session_id) {
            let thread = loaded.thread.lock().unwrap();
            let thread = thread.as_ref().ok_or(JUST_CLOSED)?;
            return Ok(thread.subscribe(after));
        }
        let of_agent = self.all().into_iter().find_map(|loaded| {
            let thread = loaded.thread.lock().unwrap();
            thread.as_ref()?.subscribe_agent(session_id, after)
        });
        of_agent.ok_or_else(|| NOT_OPEN.into())
    }

    fn changes(&self) -> broadcast::Receiver<SessionInfo> {
        self.changes.subscribe()
    }

    fn stays(&self) -> bool {
        let follows = |loaded: &Arc<Loaded>| loaded.pulls.get().is_some_and(Pulls::is_active);
        self.phones.is_enabled() || self.schedule.is_active() || self.all().iter().any(follows)
    }

    fn in_use(&self, used: bool) {
        let search = self.search.clone();
        tokio::spawn(async move { search.keep(used).await });
    }

    async fn close(&self) {
        let ids: Vec<_> = self.loaded.lock().unwrap().keys().cloned().collect();
        let closing = ids.iter().map(|id| self.unload(id));
        futures_util::future::join_all(closing).await;
        self.phones.stop().await;
        self.search.close().await;
    }
}

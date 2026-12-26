//! Everything that happens before a session starts.

use std::{
    collections::HashMap,
    env, fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    sync::{Arc, Mutex},
};

use anyhow::{Context, bail};
use pony_engine::{
    Agents, Approvals, Checkpoints, Gate, Lane, Memory, OtherServers, ProjectCopy, Projects,
    Remember, Roles, SaveArtifact, Server, SessionProject, Settings, Skills, Thread, ThreadConfig,
    UseSkill,
    hooks::Hooks,
    settings::{self, Api, ModelSettings, SandboxSettings, SearchSettings},
};
use pony_mcp::{Secrets, ServerConfig, Servers};
use pony_protocol::{
    Command, Effort,
    daemon::{Project, SessionInfo},
    new_id, now_ms,
};
use pony_providers::MODELS;
use pony_sandbox::{Options as SandboxOptions, Sandbox};
use pony_store::{KnownInfos, SessionSummary, Store};
use pony_tools::{Shell, TOOLS_VARIABLE, ToolContext, WebSearch, builtin, paths};

use crate::{Options, auth, export, hint::with_hint, secrets::CredentialStore, text};

pub struct Folders {
    /// Pony's own folder.
    pub home: PathBuf,
    /// The project folder.
    pub root: PathBuf,
}

impl Folders {
    pub fn find(cwd: Option<&Path>) -> anyhow::Result<Self> {
        let home = match env::var_os("PONY_HOME").filter(|value| !value.is_empty()) {
            Some(home) => home.into(),
            None => default_home(&dirs::home_dir().context("cannot find your home folder")?),
        };
        fs::create_dir_all(&home)
            .with_context(|| format!("cannot create the folder {}", home.display()))?;
        let root = match cwd {
            Some(folder) => folder.into(),
            None => env::current_dir()?,
        };
        Ok(Folders {
            home: folder(&home)?,
            root: folder(&root)?,
        })
    }

    pub fn store(&self) -> Store {
        Store::new(self.home.join("sessions"))
    }
}

/// Pony was called Poney at first. Its folder from then is taken over with everything in it.
fn default_home(user: &Path) -> PathBuf {
    let (home, old) = (user.join(".pony"), user.join(".poney"));
    if home.exists() || !old.is_dir() || fs::rename(&old, &home).is_ok() {
        return home;
    }
    // Windows does not move a folder while a program has files in it open. A later start will.
    old
}

/// Differs once something has changed that a session reads when it starts.
pub fn settings_mark(folders: &Folders) -> u64 {
    let Folders { home, root } = folders;
    let agents = fs::read_dir(home.join("agents"))
        .into_iter()
        .flatten()
        .flatten();
    let mut files: Vec<_> = agents.map(|entry| entry.path()).collect();
    files.sort();
    let project = root.join(".pony");
    files.extend(["config.toml", "trusted.toml"].map(|name| home.join(name)));
    files.extend(["config.toml", "config.local.toml"].map(|name| project.join(name)));
    let mut hasher = DefaultHasher::new();
    for file in files {
        fs::read(&file).ok().hash(&mut hasher);
    }
    hasher.finish()
}

pub fn folder(path: &Path) -> anyhow::Result<PathBuf> {
    let found = paths::canonical(path).ok().filter(|path| path.is_dir());
    found.with_context(|| format!("there is no folder {}", path.display()))
}

/// The ways to the servers. Sessions that use the same server wait for each other.
#[derive(Default)]
pub struct Lanes(Mutex<HashMap<String, Arc<Lane>>>);

impl Lanes {
    fn get(&self, api: Api, url: Option<&str>, limit: Option<usize>) -> Arc<Lane> {
        let server = match url {
            // One server can have both APIs, and only one of them has the version in its address.
            Some(url) => url.trim_end_matches('/').trim_end_matches("/v1").to_owned(),
            None => format!("{api:?}"),
        };
        let mut lanes = self.0.lock().unwrap();
        let lane = lanes.entry(server).or_default();
        lane.fix_limit(limit);
        lane.clone()
    }
}

/// The servers of the models that are not on the main one.
fn other_servers(settings: &Settings, lanes: &Lanes) -> OtherServers {
    let own = settings
        .models
        .iter()
        .filter(|(_, own)| own.has_own_server());
    let servers = own.map(|(name, own)| {
        let provider = auth::provider_of(name, own);
        let api = own.provider.unwrap_or_default();
        let server = provider.map(|provider| Server {
            provider: with_hint(provider, own.base_url.as_deref(), settings),
            lane: lanes.get(api, own.base_url.as_deref(), own.parallel_requests),
        });
        (name.clone(), server.map_err(|error| format!("{error:#}")))
    });
    servers.collect()
}

/// Starts threads, all with the same options.
pub struct Session {
    pub folders: Folders,
    pub settings: Settings,
    options: Options,
    server: Server,
    other_servers: OtherServers,
    resume: Option<String>,
    /// The project of the user that they belong to.
    pub project: Option<Project>,
    /// The project's folder for downloaded tools.
    tools: Option<PathBuf>,
    /// The copy of the project that the threads work in, if they do not work in the project itself.
    pub copy: Option<Arc<ProjectCopy>>,
    /// `None` if commands run without limits.
    pub sandbox: Option<Arc<Sandbox>>,
    pub skills: Arc<Skills>,
    pub roles: Roles,
    pub mcp: Servers,
    /// `None` if the model cannot search the web.
    search: Option<WebSearch>,
}

impl Session {
    pub async fn prepare(
        mut folders: Folders,
        mut options: Options,
        lanes: &Lanes,
    ) -> anyhow::Result<Self> {
        let store = folders.store();
        let mut resume = if options.continue_latest {
            let latest = store.latest_in(&folders.root)?;
            Some(latest.context("there is no session to continue in this folder")?)
        } else {
            match options.resume.as_deref() {
                None => None,
                Some("") => Some(pick(&folders)?),
                Some(query) => Some(store.resolve(query)?),
            }
        };
        let projects = Projects::new(&folders.home);
        if options.project.is_none() && resume.is_none() {
            let own = projects.of_folder(&folders.root);
            options.project = Some(own.map_err(anyhow::Error::msg)?.id);
        }
        let mut project = None;
        if let Some(name) = &options.project {
            let own = projects.named(name).map_err(anyhow::Error::msg)?;
            // The user can name another folder.
            if options.cwd.is_none() && folders.root != own.text.cwd {
                folders.root = folder(&own.text.cwd).context("the project has lost its folder")?;
            }
            options.model = options.model.or_else(|| own.text.model.clone());
            options.effort = options.effort.or(own.text.effort);
            options.mode = options.mode.or(own.text.mode);
            project = Some(own);
        }
        let mut copy = options.copy.then(new_id);
        if let Some(id) = &resume {
            // The conversation is about the files in its own folder.
            let meta = store.read(id)?.meta;
            project = meta.project.and_then(|id| projects.find(&id).ok());
            copy = meta.copy.map(|copy| copy.id);
            let own = folder(&meta.cwd).context("the folder of the session is gone")?;
            if options.cwd.is_some() && own != folders.root {
                bail!("the session belongs to {}", own.display());
            }
            folders.root = own;
        }
        if options.branch {
            let id = resume.context("--branch needs --continue or --resume")?;
            resume = Some(store.branch(&id, None)?);
        }
        if let (Some(id), None) = (&resume, &project) {
            // It is older than its project, or the user deleted the one that it had.
            let own = projects.of_folder(&folders.root);
            let own = own.map_err(anyhow::Error::msg)?;
            store.move_to(id, Some(own.id.clone()))?;
            project = Some(own);
        }
        let mut settings = Settings::load(&folders.home, &folders.root)?;
        // Commands can use its files too.
        let shared = project.iter().map(|project| project.folder.clone());
        settings.sandbox.read.extend(shared);
        let tools = project
            .as_ref()
            .map(|project| projects.tools_folder(project));
        let tools = tools.transpose().map_err(anyhow::Error::msg)?;
        settings.rules.allow.extend(options.allow.iter().cloned());
        settings.rules.deny.extend(options.deny.iter().cloned());
        let limits = &mut settings.cost_limits;
        limits.session = options.max_cost.or(limits.session);
        let url = settings.base_url.as_deref();
        let server = Server {
            provider: with_hint(auth::provider(&settings)?, url, &settings),
            lane: lanes.get(settings.provider, url, settings.parallel_requests),
        };
        let other_servers = other_servers(&settings, lanes);
        let user = dirs::home_dir();
        let mut skills = Skills::load(&folders.home, user.as_deref(), &folders.root);
        settings.warnings.append(&mut skills.warnings);
        let mut roles = Roles::load(&folders.home, user.as_deref(), &folders.root);
        settings.warnings.append(&mut roles.warnings);
        let trusted = settings::is_trusted(&folders.home, &folders.root)?;
        roles.choose_models(&settings, trusted);
        if !cfg!(windows) && !settings.sandbox.hosts.is_empty() {
            let text =
                "The sandbox setting `hosts` only works on Windows. Commands have no network.";
            settings.warnings.push(text.into());
        }
        let copy = match copy {
            None => None,
            Some(id) => {
                let copy = ProjectCopy::open(&folders.home, &folders.root, &id).await;
                let copy = copy.map_err(anyhow::Error::msg);
                Some(Arc::new(copy.context("cannot make a copy of the project")?))
            }
        };
        let sandbox = match settings.sandbox.enabled && !options.no_sandbox {
            false => None,
            true => match open_sandbox(&folders, &settings, &skills, tools.clone()).and_then(
                |sandbox| match &copy {
                    None => Ok(sandbox),
                    Some(copy) => sandbox.for_copy(copy.files.root.clone(), copy.project.clone()),
                },
            ) {
                Ok(sandbox) => Some(Arc::new(sandbox)),
                Err(reason) => {
                    settings.warnings.push(format!(
                        "Commands run without a sandbox, so check them well before you allow \
                         them. Reason: {reason}."
                    ));
                    None
                }
            },
        };
        let search = web_search(&settings).unwrap_or_else(|error| {
            let warning = format!("Pony cannot search the web: {error}.");
            settings.warnings.push(warning);
            None
        });
        let place = Folders {
            home: folders.home.clone(),
            root: match &copy {
                Some(copy) => copy.files.root.clone(),
                None => folders.root.clone(),
            },
        };
        let mcp = connect(&place, &settings).await;
        for server in mcp.status() {
            if let Err(error) = &server.tools {
                let name = &server.name;
                let warning = format!("The MCP server {name} cannot be used: {error}.");
                settings.warnings.push(warning);
            }
        }
        Ok(Session {
            sandbox,
            server,
            other_servers,
            skills: Arc::new(skills),
            roles,
            mcp,
            search,
            folders,
            settings,
            options,
            resume,
            project,
            tools,
            copy,
        })
    }

    /// The folder that the threads work in.
    pub fn root(&self) -> &Path {
        match &self.copy {
            Some(copy) => &copy.files.root,
            None => &self.folders.root,
        }
    }

    /// Removes the copy of the project, unless it has changes that the project does not have, or
    /// another session needs it. Returns whether it is still there.
    pub async fn leave_copy(&self, id: &str) -> bool {
        let Some(copy) = &self.copy else {
            return false;
        };
        let infos = self.folders.store().infos(&mut KnownInfos::default());
        let is_needed = infos.is_ok_and(|infos| is_copy_needed(&infos, id, &copy.files.root));
        is_needed || !copy.files.close().await
    }

    fn config(&self, approvals: Approvals, model: String, effort: Effort) -> ThreadConfig {
        let shell = shell(&self.settings);
        let sandbox = self.sandbox.as_deref();
        let home = &self.folders.home;
        let root = self.root();
        let rules = self.settings.rules.clone();
        let contained = sandbox.is_some_and(Sandbox::keeps_in_project);
        let projects = Projects::new(home);
        let artifacts = self.project.as_ref();
        let artifacts = artifacts.map(|project| projects.artifacts_folder(project));
        let gate = Gate::new(self.folders.root.clone(), home.clone(), shell.kind, rules);
        let gate = gate
            .with_contained(contained)
            .with_sandbox(sandbox.is_some())
            .with_tools(self.tools.clone())
            .with_artifacts(artifacts)
            .with_user_folder(shell.user_folder());
        let skills = self.skills.all.iter();
        let shared = self.project.iter().map(|project| project.folder.clone());
        // Commands write there what the model reads next, such as logs and pictures.
        let temp = sandbox.map(|sandbox| sandbox.temp().to_owned());
        let readable = skills.map(|skill| skill.folder.clone()).chain(shared);
        let readable = readable.chain(temp);
        let gate = gate.with_readable(readable.collect());
        let gate = match &self.copy {
            Some(copy) => gate.in_copy(copy.files.root.clone(), false),
            None => gate,
        };
        let mut tools = builtin(&shell, sandbox);
        // A script only gets the answer, so the findings of a review have to be in it.
        if matches!(approvals, Approvals::Decline) {
            tools.retain(|tool| tool.spec().name != "report_findings");
        }
        if let Some(search) = &self.search {
            tools.push(Arc::new(search.clone()));
        }
        if !self.skills.all.is_empty() {
            tools.push(Arc::new(UseSkill(self.skills.clone())));
        }
        let memory = self.memory().map(Arc::new);
        if let Some(memory) = &memory {
            tools.push(Arc::new(Remember(memory.clone())));
        }
        let project = self.project.as_ref();
        let project = project.map(|project| SessionProject::new(home, project.id.clone()));
        if let Some(project) = &project {
            tools.push(Arc::new(SaveArtifact(project.clone())));
        }
        tools.extend(self.mcp.tools());
        gate.set_mode(self.options.mode.unwrap_or_default());
        let checkpoints = self
            .settings
            .checkpoints
            .then(|| Checkpoints::new(home, root));
        let checkpoints = checkpoints.flatten();
        let hidden = hidden_variables(&self.settings);
        let agents = &self.settings.agents;
        ThreadConfig {
            version: crate::VERSION.into(),
            server: self.server.clone(),
            other_servers: self.other_servers.clone(),
            store: self.folders.store(),
            home: home.clone(),
            model,
            effort,
            tools,
            hooks: Hooks(self.settings.hooks.clone().into()),
            skills: self.skills.clone(),
            memory,
            gate: Arc::new(gate),
            checkpoints,
            context: ToolContext::new(root.to_owned(), shell, hidden)
                .with_sandbox(self.sandbox.clone())
                .with_tools(self.tools.clone()),
            approvals,
            context_tokens: self.settings.context_tokens,
            models: self.settings.models.clone(),
            max_requests: self.options.max_turns,
            auto: self.settings.auto.clone(),
            suggestions: self.settings.suggestions,
            finish_check: self.settings.finish_check,
            advisor: self.settings.advisor.clone(),
            cost_limits: self.settings.cost_limits,
            agents: agents
                .enabled
                .then(|| Arc::new(Agents::new(agents, self.roles.clone()))),
            copy: self.copy.clone(),
            project,
            parent: None,
        }
    }

    /// `None` if the model keeps no notes.
    pub fn memory(&self) -> Option<Memory> {
        let Folders { home, root } = &self.folders;
        self.settings.memory.then(|| Memory::new(home, root))
    }

    /// Goes on with a saved session.
    pub fn resume(&self, approvals: Approvals, id: &str) -> anyhow::Result<Thread> {
        // The session has its own model.
        let config = self.config(approvals, String::new(), Effort::default());
        Ok(Thread::resume(config, id)?)
    }

    /// Starts the session that the options ask for.
    pub fn start(&self, approvals: Approvals) -> anyhow::Result<Thread> {
        let Options { model, effort, .. } = &self.options;
        let Some(id) = &self.resume else {
            let model = model.clone().or_else(|| self.settings.model.clone());
            let model = match (model, self.settings.provider) {
                (Some(model), _) => model,
                (None, Api::Anthropic) => MODELS[0].id.into(),
                (None, Api::OpenAi) => bail!(
                    "with provider = \"openai\" you have to choose a model: set model in the \
                     settings, or use --model"
                ),
            };
            let own = ModelSettings::find(&self.settings.models, &model).and_then(|own| own.effort);
            let effort = effort.or(own).or(self.settings.effort);
            let effort = effort.unwrap_or_default();
            return self.start_new(approvals, model, effort);
        };
        // A session goes on with the model it last used, unless the user names another one.
        let thread = self.resume(approvals, id)?;
        if model.is_some() || effort.is_some() {
            thread.send(Command::Configure {
                model: model.clone(),
                effort: *effort,
            });
        }
        Ok(thread)
    }

    pub fn start_new(
        &self,
        approvals: Approvals,
        model: String,
        effort: Effort,
    ) -> anyhow::Result<Thread> {
        Ok(Thread::start(self.config(approvals, model, effort))?)
    }
}

/// Whether another session than this one still needs the copy of the project in this folder.
pub fn is_copy_needed(infos: &[SessionInfo], id: &str, copy: &Path) -> bool {
    infos
        .iter()
        .any(|info| info.session_id != id && !info.archived && info.copy.as_deref() == Some(copy))
}

fn web_search(settings: &Settings) -> Result<Option<WebSearch>, String> {
    let SearchSettings { url, key_env, .. } = &settings.search;
    let key = match key_env {
        None => None,
        Some(name) => {
            let key = env::var(name).ok().filter(|key| !key.is_empty());
            Some(key.ok_or_else(|| format!("the environment variable {name} is not set"))?)
        }
    };
    WebSearch::new(settings.search.service(), url.as_deref(), key)
}

/// Variables with credentials, which neither commands nor MCP servers get to see.
pub fn hidden_variables(settings: &Settings) -> Vec<String> {
    let mut hidden = auth::SECRET_VARIABLES.map(String::from).to_vec();
    hidden.extend(settings.api_key_env.clone());
    let models = settings.models.values();
    hidden.extend(models.filter_map(|own| own.api_key_env.clone()));
    hidden.extend(settings.search.key_env.clone());
    let servers = settings.mcp.values();
    hidden.extend(servers.flat_map(|server| server.variables()));
    // These are no secrets, and nothing works without them.
    hidden.retain(|name| !["PATH", "HOME", "USERPROFILE"].contains(&name.as_str()));
    hidden
}

pub async fn connect(folders: &Folders, settings: &Settings) -> Servers {
    let count = settings.mcp.values().filter(|s| s.enabled != Some(false));
    if count.count() > 0 && io::stderr().is_terminal() {
        eprintln!("Connecting to the MCP servers ...");
    }
    let hidden = hidden_variables(settings);
    let secrets: Arc<dyn Secrets> = Arc::new(CredentialStore::new(folders.home.clone()));
    Servers::connect(&settings.mcp, folders.root.clone(), &hidden, &secrets).await
}

fn mcp_server(folders: &Folders, name: &str) -> anyhow::Result<ServerConfig> {
    let mut settings = Settings::load(&folders.home, &folders.root)?;
    let server = settings.mcp.remove(name);
    server.with_context(|| format!("the settings have no MCP server named {name}"))
}

/// Signs in to an MCP server. `show` gets the address of the page, which also opens.
pub async fn mcp_sign_in(
    folders: &Folders,
    name: &str,
    show: impl FnOnce(&str),
) -> anyhow::Result<ServerConfig> {
    let server = mcp_server(folders, name)?;
    let secrets = Arc::new(CredentialStore::new(folders.home.clone()));
    let open = |url: &str| {
        show(url);
        open_page(url);
    };
    let done = pony_mcp::login(&server, secrets, open).await;
    done.map_err(|error| anyhow::anyhow!("{}", text::printable(&error)))?;
    Ok(server)
}

/// Returns whether there was a sign-in to forget.
pub fn mcp_sign_out(folders: &Folders, name: &str) -> anyhow::Result<bool> {
    let server = mcp_server(folders, name)?;
    let secrets = CredentialStore::new(folders.home.clone());
    pony_mcp::logout(&server, &secrets).map_err(anyhow::Error::msg)
}

/// Connects to one MCP server, and returns the names of its tools.
pub async fn check_mcp(folders: &Folders, name: &str) -> anyhow::Result<Vec<String>> {
    let mut settings = Settings::load(&folders.home, &folders.root)?;
    let hidden = hidden_variables(&settings);
    let server = settings.mcp.remove(name);
    let mut server = server.with_context(|| format!("the settings have no MCP server {name}"))?;
    // Whoever tries it wants to know whether it would work.
    server.enabled = None;
    let secrets: Arc<dyn Secrets> = Arc::new(CredentialStore::new(folders.home.clone()));
    let only = [(name.to_owned(), server)].into();
    let servers = Servers::connect(&only, folders.root.clone(), &hidden, &secrets).await;
    let status = servers.status().first().map(|status| status.tools.clone());
    servers.close().await;
    let tools = status.context("the server is gone")?;
    tools.map_err(|error| anyhow::anyhow!("{}", text::printable(&error)))
}

/// `pony mcp login`
pub async fn mcp_login(folders: &Folders, name: &str) -> anyhow::Result<()> {
    let show = |url: &str| {
        println!("Sign in on this page:\n\n{url}\n\nWaiting for the browser ...");
    };
    let server = mcp_sign_in(folders, name, show).await?;
    println!("Signed in to {name}.");
    if server
        .headers
        .keys()
        .any(|key| key.eq_ignore_ascii_case("authorization"))
    {
        println!("Note: the settings name a token for it, which is used instead.");
    }
    Ok(())
}

/// `pony mcp logout`
pub fn mcp_logout(folders: &Folders, name: &str) -> anyhow::Result<()> {
    match mcp_sign_out(folders, name)? {
        true => println!("Forgot the sign-in to {name}."),
        false => println!("There was no sign-in to {name}."),
    }
    Ok(())
}

/// Shows a page in the user's browser. If that does not work, they still have its address.
fn open_page(url: &str) {
    let (program, args): (_, &[&str]) = if cfg!(windows) {
        ("rundll32", &["url.dll,FileProtocolHandler"])
    } else if cfg!(target_os = "macos") {
        ("open", &[])
    } else {
        ("xdg-open", &[])
    };
    let mut command = std::process::Command::new(program);
    command.args(args).arg(url);
    command.stdin(Stdio::null()).stdout(Stdio::null());
    let _ = command.stderr(Stdio::null()).spawn();
}

/// `pony mcp`: says which servers work and what they offer.
pub async fn mcp(folders: &Folders) -> anyhow::Result<ExitCode> {
    let settings = Settings::load(&folders.home, &folders.root)?;
    for warning in &settings.warnings {
        eprintln!("warning: {warning}");
    }
    let servers = connect(folders, &settings).await;
    println!("{}", describe_servers(&servers));
    let failed = servers.status().iter().any(|server| server.tools.is_err());
    servers.close().await;
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

pub fn describe_servers(servers: &Servers) -> String {
    if servers.status().is_empty() {
        return "No MCP servers are set up. They go under [mcp.<name>] in the settings.".into();
    }
    let describe = |server: &pony_mcp::Status| match &server.tools {
        Ok(tools) => format!("{}: {}", server.name, text::printable(&tools.join(", "))),
        Err(error) => format!("{}: does not work, {}", server.name, text::printable(error)),
    };
    let servers: Vec<_> = servers.status().iter().map(describe).collect();
    servers.join("\n")
}

pub fn shell(settings: &Settings) -> Shell {
    match &settings.shell {
        Some(program) => Shell::new(program.clone()),
        None => Shell::detect(),
    }
}

pub fn open_sandbox(
    folders: &Folders,
    settings: &Settings,
    skills: &Skills,
    tools: Option<PathBuf>,
) -> Result<Sandbox, String> {
    let find = |path: &PathBuf| {
        let path = match (path.strip_prefix("~"), dirs::home_dir()) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => folders.root.join(path),
        };
        folder(&path).map_err(|error| format!("{error:#}, which the sandbox settings name"))
    };
    let SandboxSettings {
        write,
        read,
        network,
        hosts,
        ..
    } = &settings.sandbox;
    // The user trusts what this folder's settings say, so commands must not be able to add some.
    if settings::is_trusted(&folders.home, &folders.root).unwrap_or(true) {
        let _ = fs::create_dir(folders.root.join(".pony"));
    }
    let mut read = read.iter().map(find).collect::<Result<Vec<_>, _>>()?;
    // Skills can bring scripts of their own.
    let own = skills.all.iter().map(|skill| skill.folder.clone());
    read.extend(own.filter(|folder| !folder.starts_with(&folders.root)));
    Sandbox::new(SandboxOptions {
        root: folders.root.clone(),
        home: folders.home.clone(),
        write: write.iter().map(find).collect::<Result<_, _>>()?,
        tools,
        read,
        network: *network,
        hosts: hosts.clone(),
    })
}

/// `pony sandbox --setup` and `--remove`: changes Windows so that commands have no network, or back.
pub fn sandbox_setup(folders: &Folders, remove: bool, yes: bool) -> anyhow::Result<()> {
    println!("{}\n", pony_sandbox::describe_setup(remove)?);
    if !yes {
        if !io::stdin().is_terminal() {
            bail!("nobody can confirm this here. Add --yes if you agree");
        }
        print!("Go on? Windows then asks for your approval. [y/N] ");
        io::stdout().flush()?;
        let mut answer = String::new();
        io::stdin().read_line(&mut answer)?;
        if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
            println!("Nothing changed.");
            return Ok(());
        }
    }
    pony_sandbox::change_setup(remove, &folders.home)?;
    match remove {
        true => println!("Done. Commands can use the network again."),
        false => println!(
            "Done. Commands have no network in every Pony that you start from now on, and each \
             project has a Windows user of its own. Check it with `pony sandbox`."
        ),
    }
    Ok(())
}

/// `pony sandbox`: says what the sandbox does here, or runs a command in it.
pub fn sandbox(folders: &Folders, command: &str) -> anyhow::Result<ExitCode> {
    let settings = Settings::load(&folders.home, &folders.root)?;
    let skills = Skills::load(&folders.home, dirs::home_dir().as_deref(), &folders.root);
    let projects = Projects::new(&folders.home);
    let project = projects.first_in(&folders.root);
    let tools = project.map(|project| projects.tools_folder(&project));
    let tools = tools.transpose().map_err(anyhow::Error::msg)?;
    let sandbox = open_sandbox(folders, &settings, &skills, tools.clone());
    let sandbox = sandbox.map_err(anyhow::Error::msg);
    let sandbox = sandbox.context("the sandbox does not work here")?;
    if command.is_empty() {
        println!("The sandbox works here. Commands can write only to:");
        println!("  {}", folders.root.display());
        for folder in &settings.sandbox.write {
            println!("  {}", folder.display());
        }
        if let Some(tools) = &tools {
            println!("  {}, for downloaded tools", tools.display());
        }
        println!("  a temporary folder, which commands outside the sandbox share");
        if sandbox.limits_reading() {
            println!("In your own folder, they can read only the project and development tools.");
        }
        match (sandbox.blocks_network(), sandbox.hosts()) {
            (true, []) => println!("They have no network."),
            (true, hosts) => println!("They can only reach these hosts: {}", hosts.join(", ")),
            (false, _) => println!("They can use the network."),
        }
        if let Some(problem) = sandbox.network_problem() {
            println!("To change that: {problem}.");
        } else if let Some(problem) = sandbox.pipe_problem() {
            println!("Some programs, such as Node.js, cannot read each other's output: {problem}.");
        }
        if !settings.sandbox.enabled {
            println!("Your settings turn it off.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let _guard = sandbox.prepare()?;
    let mut command = shell(&settings)
        .command(command, &folders.root, Some(&sandbox))
        .into_std();
    for name in auth::SECRET_VARIABLES {
        command.env_remove(name);
    }
    if let Some(tools) = tools {
        command.env(TOOLS_VARIABLE, tools);
    }
    let status = command.stdin(Stdio::null()).status()?;
    let code = status.code().and_then(|code| u8::try_from(code).ok());
    Ok(ExitCode::from(code.unwrap_or(1)))
}

/// Lets the user choose one of the folder's sessions.
fn pick(folders: &Folders) -> anyhow::Result<String> {
    let mut sessions = folders.store().list()?;
    sessions.retain(|session| session.cwd == folders.root && session.parent.is_none());
    if sessions.is_empty() {
        bail!("there is no session to resume in this folder");
    }
    if !io::stdin().is_terminal() {
        bail!("name the session to resume. `pony sessions` lists them");
    }
    sessions.truncate(20);
    for (index, session) in sessions.iter().enumerate() {
        println!("{:>3}  {}", index + 1, describe(session));
    }
    print!("Resume which session? [1] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let number = match answer.trim() {
        "" => 1,
        text => text.parse::<usize>().context("that is not a number")?,
    };
    let chosen = number.checked_sub(1).and_then(|index| sessions.get(index));
    Ok(chosen.context("there is no such session")?.id.clone())
}

fn describe(session: &SessionSummary) -> String {
    let title = session.name.as_ref().unwrap_or(&session.preview);
    let title = text::shorten(&text::printable(title), 60);
    format!("{:>8}  {title}", age(session.updated_ms))
}

fn age(at_ms: u64) -> String {
    let minutes = now_ms().saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

pub fn print_sessions(folders: &Folders, all: bool) -> anyhow::Result<()> {
    let mut sessions = folders.store().list()?;
    sessions.retain(|s| s.parent.is_none() && (all || s.cwd == folders.root));
    if sessions.is_empty() {
        println!("No sessions.");
    }
    for session in sessions {
        print!("{}  {}", session.id, describe(&session));
        match all {
            true => println!("  ({})", session.cwd.display()),
            false => println!(),
        }
    }
    Ok(())
}

/// `pony export`
pub fn export(
    folders: &Folders,
    session: Option<&str>,
    output: Option<&Path>,
) -> anyhow::Result<()> {
    let store = folders.store();
    let id = match session {
        Some(query) => store.resolve(query)?,
        None => {
            let latest = store.latest_in(&folders.root)?;
            latest.context("there is no session in this folder")?
        }
    };
    let session = store.read(&id)?;
    match output {
        Some(path) => export::write(&session, path),
        None => Ok(io::stdout().write_all(export::markdown(&session).as_bytes())?),
    }
}

pub fn trust(folders: &Folders, trust: bool) -> anyhow::Result<()> {
    settings::set_trusted(&folders.home, &folders.root, trust)?;
    let root = folders.root.display();
    match trust {
        true => println!(
            "Trusted {root}. Its .pony/config.toml can now allow tool calls, choose the \
             model, shell and cost limit, and start hooks and MCP servers."
        ),
        false => println!("No longer trusting {root}."),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_folder_with_the_old_name_is_taken_over() {
        let user = tempfile::tempdir().unwrap();
        let (home, old) = (user.path().join(".pony"), user.path().join(".poney"));
        assert_eq!(default_home(user.path()), home);
        fs::create_dir(&old).unwrap();
        fs::write(old.join("config.toml"), "old").unwrap();
        assert_eq!(default_home(user.path()), home);
        assert!(!old.exists());
        // A folder with the new name is never replaced.
        fs::create_dir(&old).unwrap();
        assert_eq!(default_home(user.path()), home);
        assert_eq!(fs::read_to_string(home.join("config.toml")).unwrap(), "old");
    }
}

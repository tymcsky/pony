//! Local models: starting and stopping their servers, and finding out which one runs.
//!
//! A server such as llama-server holds one model and takes most of the graphics memory, so models
//! usually share an address and take turns. A server goes on when Pony ends, because loading it
//! again takes a while. Servers that the user started in another way are found by their address.
//! Some, such as Ollama, hold many models and load them when asked.

mod process;
mod script;

use std::{
    collections::{BTreeMap, HashMap},
    env,
    fs::{self, File},
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::{Duration, SystemTime},
};

use pony_protocol::daemon::{Gpu, LocalModel, LocalState, ModelFile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    process::{Child, Command},
    time::{Instant, sleep},
};

pub use script::{quote, read_command};

const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// How long a server has to end, and the system to give its port back.
const STOP_LIMIT: Duration = Duration::from_secs(15);
/// How to get llama-server.
pub const INSTALL: &str = if cfg!(windows) {
    "winget install llama.cpp"
} else {
    "brew install llama.cpp"
};
const MAX_LOG_BYTES: usize = 20_000;
/// How long a server can load after the command that started it has ended.
const LOAD_LIMIT: Duration = Duration::from_secs(60);
/// A container also hides why it takes so long.
const CONTAINER_LIMIT: Duration = Duration::from_secs(600);
const DEFAULT_PROGRAM: &str = "llama-server";

/// How to start the server of a model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProgram {
    /// `llama-server` if it is missing.
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    /// Where it runs. The folder of the program if it is missing.
    pub folder: Option<PathBuf>,
    /// The command that stops it, if it does not end with the program that started it.
    #[serde(default)]
    pub stop: Vec<String>,
}

impl ServerProgram {
    /// The file with the model, which tells which one a server has loaded.
    fn model_file(&self) -> Option<&str> {
        let named = |arg: &&String| ["-m", "--model"].contains(&arg.as_str());
        let at = self.args.iter().position(|arg| named(&arg))?;
        self.args.get(at + 1).map(String::as_str)
    }

    /// Whether it loads the model in this file. Only the names are compared, because a server can see
    /// the file in another folder, such as one in a container.
    pub fn has(&self, file: &str) -> bool {
        self.model_file().map(file_name) == Some(file_name(file))
    }

    fn program(&self) -> &str {
        self.program.as_deref().unwrap_or(DEFAULT_PROGRAM)
    }

    /// Whether it is llama.cpp's own server, which says what it has loaded.
    fn is_llama(&self) -> bool {
        is_llama(&stem(self.program()))
    }

    /// Whether it has many models, and does not have to end for another one.
    fn is_shared(&self) -> bool {
        ["ollama", "lms", "local-ai", "llama-swap"].contains(&stem(self.program()).as_str())
    }

    fn hash(&self) -> u64 {
        let mut hasher = DefaultHasher::new();
        Hash::hash(self, &mut hasher);
        hasher.finish()
    }
}

/// A model that Pony can start.
#[derive(Clone, Debug)]
pub struct Startable {
    pub name: String,
    pub url: String,
    /// What the server calls it, if that is something else.
    pub model: Option<String>,
    pub server: ServerProgram,
}

impl Startable {
    fn is_in(&self, names: &[String]) -> bool {
        let own = self.model.as_deref().unwrap_or(&self.name);
        // Ollama adds this to a name without a version.
        let same = |name: &String| name == own || name.strip_suffix(":latest") == Some(own);
        names.iter().any(same)
    }
}

/// What Pony started at an address. This is in a file, because the app and the terminal can both
/// start servers, and because they go on after Pony has ended.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Started {
    name: String,
    pid: u32,
    /// Its file name. The system gives the numbers of processes to others later.
    #[serde(default)]
    program: String,
    /// Which command it was, because several models can share one server.
    #[serde(default)]
    server: u64,
    #[serde(default)]
    stop: Vec<String>,
    /// When the command ended without an error, in seconds. The server goes on without it.
    #[serde(default)]
    left: Option<u64>,
    /// Whether the server has answered since then.
    #[serde(default)]
    answered: bool,
}

impl Started {
    fn is_for(&self, model: &Startable) -> bool {
        self.name == model.name || self.server == model.server.hash()
    }

    /// Whether the server can still come, although its command has ended.
    fn is_awaited(&self) -> bool {
        let container = ["docker", "podman", "nerdctl"].contains(&stem(&self.program).as_str());
        let limit = if container {
            CONTAINER_LIMIT
        } else {
            LOAD_LIMIT
        };
        let over = |left: u64| now().saturating_sub(left) >= limit.as_secs();
        !self.answered && self.left.is_some_and(|left| !over(left))
    }

    async fn runs(&self) -> bool {
        if self.left.is_some() {
            return false;
        }
        let program = process::program_of(self.pid).await;
        // Linux only knows the first 15 bytes.
        program.is_some_and(|name| !name.is_empty() && self.program.starts_with(&name))
    }
}

#[derive(Default)]
struct State {
    /// The ones that this process started itself, by port.
    children: HashMap<u16, Child>,
    /// Why the server of a model ended by itself.
    failed: HashMap<String, String>,
}

pub struct LocalServers {
    folder: PathBuf,
    client: reqwest::Client,
    state: Mutex<State>,
    /// Held while a server is started or stopped.
    changing: tokio::sync::Mutex<()>,
}

/// What answers at an address.
enum Answer {
    Nothing,
    Loading,
    Ready {
        /// What llama-server says about itself. Other servers have no such page.
        props: Option<Value>,
        /// The names of its models, if it says them.
        models: Option<Vec<String>>,
    },
}

impl LocalServers {
    /// `folder` is where the logs go.
    pub fn new(folder: PathBuf) -> Self {
        let client = reqwest::Client::builder()
            .timeout(PROBE_LIMIT)
            // Nobody else has to know about servers on this computer.
            .no_proxy()
            .build();
        LocalServers {
            client: client.expect("the client has no settings that can fail"),
            state: Mutex::default(),
            changing: tokio::sync::Mutex::default(),
            folder,
        }
    }

    fn list(&self) -> PathBuf {
        self.folder.join("started.json")
    }

    fn log_file(&self, name: &str) -> PathBuf {
        let letter = |c: char| {
            if c.is_alphanumeric() || "-_.".contains(c) {
                c
            } else {
                '_'
            }
        };
        self.folder.join(format!(
            "{}.log",
            name.chars().map(letter).collect::<String>()
        ))
    }

    fn started(&self) -> HashMap<u16, Started> {
        let text = fs::read(self.list()).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    fn change_started(&self, change: impl FnOnce(&mut HashMap<u16, Started>)) {
        let mut started = self.started();
        change(&mut started);
        let text = serde_json::to_vec(&started).unwrap_or_default();
        // Without it, a server is still found by its address.
        let _ = fs::create_dir_all(&self.folder).and_then(|()| fs::write(self.list(), text));
    }

    async fn ask(&self, url: &str) -> Answer {
        let root = url.trim_end_matches('/').trim_end_matches("/v1");
        match self.client.get(format!("{root}/props")).send().await {
            Err(error) if error.is_connect() => Answer::Nothing,
            // It is there, but too busy to answer.
            Err(_) => Answer::Loading,
            // llama-server says this until the model is loaded.
            Ok(answer) if answer.status().as_u16() == 503 => Answer::Loading,
            Ok(answer) => {
                let body = answer.bytes().await.unwrap_or_default();
                let props: Option<Value> = serde_json::from_slice(&body).ok();
                let props = props.filter(|props| props["model_path"].is_string());
                let models = match props {
                    Some(_) => None,
                    None => self.names(root).await,
                };
                Answer::Ready { props, models }
            }
        }
    }

    async fn names(&self, root: &str) -> Option<Vec<String>> {
        let answer = self.client.get(format!("{root}/v1/models")).send().await;
        let body = answer.ok()?.bytes().await.ok()?;
        let list: Value = serde_json::from_slice(&body).ok()?;
        let models = list["data"].as_array()?.iter();
        Some(
            models
                .filter_map(|model| Some(model["id"].as_str()?.to_owned()))
                .collect(),
        )
    }

    /// Notices servers that ended by themselves.
    fn check_children(&self) {
        let (left, ended): (Vec<_>, Vec<_>) = {
            let mut state = self.state.lock().unwrap();
            let children = state.children.iter_mut();
            let ended = children.filter_map(|(port, child)| {
                let pid = child.id().unwrap_or_default();
                let well = match child.try_wait() {
                    Ok(None) => return None,
                    Ok(Some(status)) => status.success(),
                    Err(_) => false,
                };
                Some((*port, pid, well))
            });
            let ended: Vec<_> = ended.collect();
            for (port, ..) in &ended {
                state.children.remove(port);
            }
            let started = self.started();
            // `docker run -d` and others end once the server runs.
            let leaves = |port: &u16| {
                let started = started.get(port);
                started.is_some_and(|started| !is_llama(&stem(&started.program)))
            };
            ended
                .into_iter()
                .partition(|(port, _, well)| *well && leaves(port))
        };
        if !left.is_empty() {
            self.change_started(|all| {
                for (port, pid, _) in &left {
                    if let Some(own) = all.get_mut(port).filter(|own| own.pid == *pid) {
                        own.left = Some(now());
                    }
                }
            });
        }
        if ended.is_empty() {
            return;
        }
        let ended: Vec<_> = ended.iter().map(|(port, pid, _)| (*port, *pid)).collect();
        // Another process of Pony may have stopped it, and started something else there.
        let is_ended = |port: &u16, started: &Started| ended.contains(&(*port, started.pid));
        let started = self.started().into_iter();
        for (_, Started { name, .. }) in started.filter(|(port, own)| is_ended(port, own)) {
            self.fail(name, "It ended without saying why.", false);
        }
        self.change_started(|started| started.retain(|port, own| !is_ended(port, own)));
    }

    /// Keeps the end of its log as the reason, after `what` or in place of it.
    fn fail(&self, name: String, what: &str, both: bool) {
        let log = self.log(&name);
        let lines: Vec<_> = log.lines().filter(|line| !line.trim().is_empty()).collect();
        let mut why = lines[lines.len().saturating_sub(6)..].to_vec();
        if both || why.is_empty() {
            why.insert(0, what);
        }
        let why = why.join("\n");
        self.state.lock().unwrap().failed.insert(name, why);
    }

    /// Forgets servers that another process of Pony started or that go on without their command,
    /// and that no longer run.
    async fn check_others(&self, silent: &[u16]) {
        for (port, started) in self.started() {
            if started.left.is_some() {
                if !silent.contains(&port) {
                    if !started.answered {
                        self.change_started(|all| {
                            all.entry(port).and_modify(|own| own.answered = true);
                        });
                    }
                } else if !started.is_awaited() {
                    self.change_started(|all| drop(all.remove(&port)));
                    if !started.answered {
                        let what =
                            format!("The command ended, but nothing answers at port {port}.");
                        self.fail(started.name, &what, true);
                    }
                }
                continue;
            }
            let is_own = self.state.lock().unwrap().children.contains_key(&port);
            if !is_own && silent.contains(&port) && !started.runs().await {
                self.change_started(|all| drop(all.remove(&port)));
            }
        }
    }

    /// Keeps other processes of Pony from starting or stopping a server at the same time. It ends
    /// with the file.
    async fn lock(&self) -> Result<File, String> {
        let broken =
            |error: std::io::Error| format!("Cannot use {}: {error}", self.folder.display());
        fs::create_dir_all(&self.folder).map_err(broken)?;
        let file = File::create(self.folder.join("lock")).map_err(broken)?;
        let deadline = Instant::now() + 2 * STOP_LIMIT;
        while file.try_lock().is_err() {
            if Instant::now() >= deadline {
                return Err("Another Pony is still starting or stopping a model.".into());
            }
            sleep(Duration::from_millis(100)).await;
        }
        Ok(file)
    }

    /// What runs, for all of these models.
    pub async fn status(&self, models: &[Startable]) -> Vec<LocalModel> {
        self.check_children();
        let mut answers: BTreeMap<&str, Answer> = BTreeMap::new();
        for model in models {
            if !answers.contains_key(model.url.as_str()) {
                answers.insert(&model.url, self.ask(&model.url).await);
            }
        }
        let silent = answers
            .iter()
            .filter(|(_, answer)| matches!(answer, Answer::Nothing));
        let silent: Vec<u16> = silent.filter_map(|(url, _)| port(url).ok()).collect();
        self.check_others(&silent).await;
        let all = self.started();
        let state = self.state.lock().unwrap();
        let started = |url: &str| port(url).ok().and_then(|port| all.get(&port));
        let describe = |model: &Startable| {
            let own = started(&model.url).is_some_and(|started| started.is_for(model));
            let mut info = LocalModel {
                name: model.name.clone(),
                url: model.url.clone(),
                state: LocalState::Stopped,
                context: None,
                slots: None,
                instead: None,
                problem: None,
                offers: None,
            };
            match &answers[model.url.as_str()] {
                Answer::Nothing | Answer::Loading if own => info.state = LocalState::Starting,
                Answer::Nothing => info.problem = state.failed.get(&model.name).cloned(),
                Answer::Loading => {
                    let other = started(&model.url).map(|started| started.name.clone());
                    info.instead = Some(other.unwrap_or("another model".into()));
                }
                Answer::Ready {
                    props: None,
                    models,
                } if !model.server.is_llama() => {
                    let names = models.as_deref().unwrap_or_default();
                    let has = model.is_in(names);
                    let started = started(&model.url);
                    let shares = models.is_some() && model.server.is_shared();
                    if own || (started.is_none() && (has || shares)) {
                        info.state = LocalState::Running;
                        info.offers = models.clone().filter(|_| !has);
                    } else {
                        let other = started.map(|started| started.name.clone());
                        let only = (names.len() == 1).then(|| names[0].clone());
                        info.instead = Some(other.or(only).unwrap_or("another server".into()));
                    }
                }
                Answer::Ready { props, .. } => {
                    let known = started(&model.url).map(|started| started.name.as_str());
                    let running = who(models, &model.url, known, props.as_ref());
                    if running == Ok(&model.name) {
                        let props = props.as_ref();
                        let number = |value: &Value| value.as_u64().filter(|number| *number > 0);
                        info.state = LocalState::Running;
                        info.slots = props.and_then(|props| number(&props["total_slots"]));
                        info.context = props.and_then(|props| {
                            number(&props["default_generation_settings"]["n_ctx"])
                        });
                    } else {
                        info.instead = Some(running.map_or_else(|other| other, Into::into));
                    }
                }
            }
            info
        };
        models.iter().map(describe).collect()
    }

    /// Whether a server can be used now. One that is not on this computer always counts as such.
    pub async fn is_ready(&self, url: &str) -> bool {
        port(url).is_err() || matches!(self.ask(url).await, Answer::Ready { .. })
    }

    /// Starts the server of a model, in place of the one that is at its address. Returns once the
    /// program runs. Loading the model takes longer, which [`LocalServers::status`] shows. If the
    /// model is loading already, that goes on. The server does not see the variables in `hidden`.
    pub async fn start(&self, model: &Startable, hidden: &[String]) -> Result<(), String> {
        let port = port(&model.url)?;
        let _changing = self.changing.lock().await;
        let _lock = self.lock().await?;
        self.check_children();
        let hash = model.server.hash();
        let own = self.started().remove(&port);
        if let Some(own) = &own
            && (own.name == model.name || (own.server == hash && !model.server.is_llama()))
            && (own.runs().await || own.is_awaited())
            && !matches!(self.ask(&model.url).await, Answer::Ready { .. })
        {
            return Ok(());
        }
        // A server that has many models can be from anywhere, such as Ollama with its own app. It
        // only starts again if its command is another one now.
        if !model.server.is_llama() && own.is_none_or(|own| own.server == hash) {
            let status = self.status(std::slice::from_ref(model)).await;
            if status[0].state == LocalState::Running {
                return Ok(());
            }
        }
        let program = model.server.program();
        let path = match (&model.server.folder, &model.server.program) {
            (_, None) => llama_server(std::iter::empty()),
            (Some(folder), _) => which::which_in(program, env::var_os("PATH"), folder).ok(),
            (None, _) => which::which(program).ok(),
        };
        let path = path.ok_or_else(|| match is_llama(&stem(program)) {
            true => format!(
                "There is no program {program}. Install llama.cpp, or choose where it is: \
                 {INSTALL}"
            ),
            false => format!("There is no program {program}. Install it, or write its whole path."),
        })?;
        // Another one can have it in a container.
        if model.server.is_llama()
            && let Some(file) = model.server.model_file()
            && Path::new(file).is_absolute()
            && !Path::new(file).exists()
        {
            return Err(format!("There is no file {file}."));
        }
        self.end(port, None).await?;
        let broken = |error: std::io::Error| format!("Cannot start {program}: {error}");
        fs::create_dir_all(&self.folder).map_err(broken)?;
        let log = File::create(self.log_file(&model.name)).map_err(broken)?;
        let mut command = Command::new(&path);
        for name in hidden {
            command.env_remove(name);
        }
        command
            .envs(&model.server.env)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(broken)?)
            .stderr(log);
        process::pass(&mut command, &path, &model.server.args);
        let folder = model.server.folder.as_deref().or(path.parent());
        if let Some(folder) = folder.filter(|folder| folder.is_dir()) {
            command.current_dir(folder);
        }
        process::detach(&mut command);
        let child = command.spawn().map_err(broken)?;
        let started = Started {
            name: model.name.clone(),
            pid: child.id().unwrap_or_default(),
            program: file_name(&path.to_string_lossy()).into(),
            server: hash,
            stop: model.server.stop.clone(),
            left: None,
            answered: false,
        };
        self.change_started(|all| drop(all.insert(port, started)));
        let mut state = self.state.lock().unwrap();
        state.failed.remove(&model.name);
        state.children.insert(port, child);
        Ok(())
    }

    /// Stops the server of a model, whoever started it.
    pub async fn stop(&self, model: &Startable) -> Result<(), String> {
        let port = port(&model.url)?;
        let _changing = self.changing.lock().await;
        let _lock = self.lock().await?;
        self.end(port, Some(&model.server)).await
    }

    /// Stops all servers that Pony started, and no others.
    pub async fn stop_started(&self) -> Result<(), String> {
        let _changing = self.changing.lock().await;
        let _lock = self.lock().await?;
        self.check_children();
        for (port, own) in self.started() {
            // The system may have given its number to another program.
            if own.runs().await || !own.stop.is_empty() {
                self.end(port, None).await?;
            } else {
                self.change_started(|started| drop(started.remove(&port)));
            }
        }
        Ok(())
    }

    /// Ends what is at a port. `wanted` is the server that the user wants to stop, which may be from
    /// somewhere else.
    async fn end(&self, port: u16, wanted: Option<&ServerProgram>) -> Result<(), String> {
        let own = self.started().remove(&port);
        let stop = own.as_ref().map(|own| &own.stop);
        let stop = stop.or(wanted.map(|server| &server.stop));
        if let Some([program, args @ ..]) = stop.map(Vec::as_slice) {
            let args: Vec<_> = args.iter().map(String::as_str).collect();
            process::output_within(2 * STOP_LIMIT, program, &args).await?;
        }
        self.change_started(|started| drop(started.remove(&port)));
        let child = self.state.lock().unwrap().children.remove(&port);
        if let Some(mut child) = child {
            // It may not listen yet.
            if let Some(pid) = child.id() {
                process::end_all(pid).await?;
            }
            let _ = tokio::time::timeout(STOP_LIMIT, child.wait()).await;
        } else if let Some(own) = &own
            && own.runs().await
        {
            // Another process of Pony started it.
            process::end_all(own.pid).await?;
        }
        let deadline = Instant::now() + STOP_LIMIT;
        let mut asked = None;
        while let Some(owner) = process::listening(port).await? {
            let name = stem(&owner.name);
            // Some systems cut the name.
            let is_wanted = |server: &ServerProgram| {
                let wanted = stem(server.program());
                name.len() > 3 && server.stop.is_empty() && wanted.starts_with(&name)
            };
            let is_model = is_llama(&name)
                || wanted.is_some_and(is_wanted)
                || own.as_ref().is_some_and(|own| own.pid == owner.pid);
            if !is_model && own.is_some() && Instant::now() < deadline {
                // It was started by the program that just ended, and needs a moment.
                sleep(Duration::from_millis(200)).await;
                continue;
            }
            // This could be anything, such as a database.
            if !is_model {
                return Err(format!(
                    "Port {port} is used by {}, which Pony did not start. Stop it yourself, or \
                     choose another port.",
                    owner.name
                ));
            }
            if asked != Some(owner.pid) {
                process::end(owner.pid).await?;
                asked = Some(owner.pid);
            }
            if Instant::now() >= deadline {
                return Err(format!("{} does not end.", owner.name));
            }
            sleep(Duration::from_millis(200)).await;
        }
        Ok(())
    }

    /// The end of what the server of a model wrote.
    pub fn log(&self, name: &str) -> String {
        let bytes = fs::read(self.log_file(name)).unwrap_or_default();
        let start = bytes.len().saturating_sub(MAX_LOG_BYTES);
        String::from_utf8_lossy(&bytes[start..]).into_owned()
    }
}

/// Which model a server has loaded. The error is something else than one of `models`.
fn who<'a>(
    models: &'a [Startable],
    url: &str,
    started: Option<&'a str>,
    props: Option<&Value>,
) -> Result<&'a str, String> {
    let loaded = props
        .and_then(|props| props["model_path"].as_str())
        .map(file_name);
    let same = |model: &&Startable| {
        model.url == url && loaded.is_some() && model.server.model_file().map(file_name) == loaded
    };
    // Two entries can have the same model with different options. A command that downloads its model
    // does not say which file that is.
    let fits = |model: &Startable| same(&model) || model.server.model_file().is_none();
    if let Some(name) = started
        && (loaded.is_none() || models.iter().any(|model| model.name == name && fits(model)))
    {
        return Ok(name);
    }
    let found = models.iter().find(same).map(|model| model.name.as_str());
    found.ok_or_else(|| loaded.unwrap_or("another server").to_owned())
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

/// The name of a program without its folder and ending, in small letters.
fn stem(program: &str) -> String {
    let name = file_name(program).to_lowercase();
    name.strip_suffix(".exe").map(String::from).unwrap_or(name)
}

fn is_llama(stem: &str) -> bool {
    stem.contains("llama")
        && !["ollama", "llama-swap", "ramalama"]
            .iter()
            .any(|other| stem.starts_with(other))
}

fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.unwrap_or_default().as_secs()
}

/// Where llama-server is: with the models that are set up, or where its installers put it.
pub fn llama_server<'a>(servers: impl Iterator<Item = &'a ServerProgram>) -> Option<PathBuf> {
    let mut set_up = servers.filter_map(|server| server.program.as_deref().map(PathBuf::from));
    let set_up = set_up.find(|path| {
        path.is_absolute() && stem(&path.to_string_lossy()) == DEFAULT_PROGRAM && path.is_file()
    });
    set_up
        .or_else(|| which::which(DEFAULT_PROGRAM).ok())
        .or_else(|| {
            // An app that already runs does not see a change of PATH.
            let program = format!("{DEFAULT_PROGRAM}{}", env::consts::EXE_SUFFIX);
            let mut folders: Vec<PathBuf> = [
                "/opt/homebrew/bin",
                "/usr/local/bin",
                "/home/linuxbrew/.linuxbrew/bin",
            ]
            .map(PathBuf::from)
            .into();
            if let Some(data) = env::var_os("LOCALAPPDATA") {
                let winget = PathBuf::from(data).join("Microsoft").join("WinGet");
                folders.push(winget.join("Links"));
                let packages = fs::read_dir(winget.join("Packages"));
                let packages = packages.into_iter().flatten().flatten();
                let own = packages.filter(|entry| {
                    let name = entry.file_name().to_string_lossy().to_lowercase();
                    name.starts_with("ggml.llamacpp")
                });
                folders.extend(own.map(|entry| entry.path()));
            }
            let mut files = folders.into_iter().map(|folder| folder.join(&program));
            files.find(|file| file.is_file())
        })
}

/// Whether the address is on this computer.
pub fn is_local(url: &str) -> bool {
    port(url).is_ok()
}

/// The port of an address on this computer.
fn port(url: &str) -> Result<u16, String> {
    let parsed = reqwest::Url::parse(url).map_err(|_| format!("{url} is not an address."))?;
    match parsed.host_str() {
        Some("127.0.0.1" | "localhost" | "[::1]" | "0.0.0.0") => {}
        _ => {
            return Err(format!(
                "{url} is not on this computer, so Pony cannot start it."
            ));
        }
    }
    parsed
        .port_or_known_default()
        .ok_or_else(|| format!("{url} has no port."))
}

/// The model files in these folders.
pub fn model_files(folders: &[PathBuf]) -> Vec<ModelFile> {
    let mut files = Vec::new();
    for folder in folders {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        for entry in entries {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_lowercase();
            // Of a model in several files, the server wants the first one.
            let later_part = lower.contains("-of-") && !lower.contains("-00001-of-");
            if !lower.ends_with(".gguf") || later_part || lower.contains("mmproj") {
                continue;
            }
            let bytes = fs::metadata(&path).map_or(0, |data| data.len());
            files.push(ModelFile { name, path, bytes });
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files.dedup_by(|a, b| a.path == b.path);
    files
}

/// Where model files probably are: next to the ones that are set up, and below the programs.
pub fn model_folders<'a>(servers: impl Iterator<Item = &'a ServerProgram>) -> Vec<PathBuf> {
    let mut folders = Vec::new();
    for server in servers {
        let file = server.model_file().map(Path::new);
        folders.extend(file.and_then(Path::parent).map(Path::to_path_buf));
        let program = server.program.as_deref().map(Path::new);
        folders.extend(
            program
                .and_then(Path::parent)
                .map(|folder| folder.join("models")),
        );
    }
    folders.retain(|folder| folder.is_absolute());
    folders.sort();
    folders.dedup();
    folders
}

/// The graphics memory, if there is an NVIDIA card.
pub async fn gpu() -> Option<Gpu> {
    let query = [
        "--query-gpu=name,memory.used,memory.total",
        "--format=csv,noheader,nounits",
    ];
    let output = process::output("nvidia-smi", &query).await.ok()?;
    read_gpu(&output)
}

fn read_gpu(output: &str) -> Option<Gpu> {
    let mut fields = output.lines().next()?.split(',').map(str::trim);
    Some(Gpu {
        name: fields.next()?.into(),
        used_mb: fields.next()?.parse().ok()?,
        total_mb: fields.next()?.parse().ok()?,
    })
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
    };

    use serde_json::json;

    use super::*;

    const PORT: &str = "PONY_TEST_SERVER_PORT";
    const FILE: &str = "PONY_TEST_SERVER_FILE";

    /// Not a test, but the server that the tests start: this program with other options.
    #[test]
    fn fake_server() {
        let Ok(port) = env::var(PORT) else { return };
        let file = env::var(FILE).unwrap();
        if file == "broken" {
            eprintln!("not enough memory");
            std::process::exit(1);
        }
        if file == "slow" {
            std::thread::sleep(Duration::from_secs(60));
        }
        let listener = TcpListener::bind(("127.0.0.1", port.parse().unwrap())).unwrap();
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = [0; 4096];
            let size = stream.read(&mut request).unwrap_or(0);
            if file == "ollama" {
                let is_list = request[..size].starts_with(b"GET /v1/models ");
                let body = json!({ "data": [{ "id": "small:latest" }, { "id": "big:7b" }] });
                let body = if is_list {
                    body.to_string()
                } else {
                    "404".into()
                };
                let head = if is_list { "200 OK" } else { "404 Not Found" };
                let size = body.len();
                let head = format!("HTTP/1.1 {head}\r\ncontent-length: {size}");
                let _ = write!(stream, "{head}\r\nconnection: close\r\n\r\n{body}");
                continue;
            }
            let settings = json!({ "n_ctx": 4096 });
            let body = json!({ "model_path": format!("/models/{file}"), "total_slots": 2,
                "default_generation_settings": settings });
            let body = body.to_string();
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(format!("{head}{body}").as_bytes());
        }
    }

    fn free_port() -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    }

    fn model(name: &str, port: u16, file: &str) -> Startable {
        let args = [
            "--exact",
            "tests::fake_server",
            "--nocapture",
            "--",
            "-m",
            file,
        ];
        let env = [(PORT, port.to_string()), (FILE, file.into())];
        Startable {
            name: name.into(),
            url: format!("http://127.0.0.1:{port}"),
            model: None,
            server: ServerProgram {
                program: Some(env::current_exe().unwrap().display().to_string()),
                args: args.map(String::from).to_vec(),
                env: env.map(|(name, value)| (name.to_owned(), value)).into(),
                ..ServerProgram::default()
            },
        }
    }

    async fn wait_for(
        servers: &LocalServers,
        models: &[Startable],
        wanted: [LocalState; 2],
    ) -> Vec<LocalModel> {
        for _ in 0..200 {
            let status = servers.status(models).await;
            if [status[0].state, status[1].state] == wanted {
                return status;
            }
            sleep(Duration::from_millis(100)).await;
        }
        panic!(
            "the servers do not get there: {:?}",
            servers.status(models).await
        );
    }

    #[tokio::test]
    async fn a_model_takes_the_place_of_another_one() {
        use LocalState::{Running, Stopped};
        let folder = tempfile::tempdir().unwrap();
        let servers = LocalServers::new(folder.path().into());
        let port = free_port();
        let models = [
            model("one", port, "one.gguf"),
            model("two", port, "two.gguf"),
        ];
        assert_eq!(servers.status(&models).await[0].state, Stopped);
        servers.start(&models[0], &[]).await.unwrap();
        let status = wait_for(&servers, &models, [Running, Stopped]).await;
        assert_eq!((status[0].context, status[0].slots), (Some(4096), Some(2)));
        assert_eq!(status[1].instead.as_deref(), Some("one"));
        servers.start(&models[1], &[]).await.unwrap();
        wait_for(&servers, &models, [Stopped, Running]).await;

        // Another process of Pony knows what this one started.
        let later = LocalServers::new(folder.path().into());
        wait_for(&later, &models, [Stopped, Running]).await;
        later.stop(&models[1]).await.unwrap();
        assert!(process::listening(port).await.unwrap().is_none());
        assert_eq!(later.status(&models).await[1].state, Stopped);
    }

    #[tokio::test]
    async fn a_model_that_loads_is_not_started_again() {
        let folder = tempfile::tempdir().unwrap();
        let [first, second] = [(); 2].map(|()| LocalServers::new(folder.path().into()));
        let port = free_port();
        let models = [model("slow", port, "slow"), model("other", port, "x")];
        first.start(&models[0], &[]).await.unwrap();
        let pid = first.started()[&port].pid;
        second.start(&models[0], &[]).await.unwrap();
        assert_eq!(second.started()[&port].pid, pid);
        assert_eq!(first.status(&models).await[0].state, LocalState::Starting);
        // It does not listen yet, but has to go all the same.
        second.start(&models[1], &[]).await.unwrap();
        for _ in 0..50 {
            if process::program_of(pid).await.is_none() {
                let wanted = [LocalState::Stopped, LocalState::Running];
                let status = wait_for(&first, &models, wanted).await;
                assert_eq!(status[0].problem, None);
                return second.stop(&models[1]).await.unwrap();
            }
            sleep(Duration::from_millis(100)).await;
        }
        panic!("the first server goes on");
    }

    #[tokio::test]
    async fn a_server_that_fails_says_why() {
        let folder = tempfile::tempdir().unwrap();
        let servers = LocalServers::new(folder.path().into());
        let models = [model("bad", free_port(), "broken")];
        servers.start(&models[0], &[]).await.unwrap();
        for _ in 0..200 {
            let status = servers.status(&models).await.remove(0);
            if let Some(problem) = status.problem {
                assert!(problem.contains("not enough memory"), "{problem}");
                assert_eq!(status.state, LocalState::Stopped);
                return;
            }
            sleep(Duration::from_millis(100)).await;
        }
        panic!("the failure is not noticed");
    }

    /// A program with this name that starts the fake server, as its child or on its own.
    #[cfg(unix)]
    fn wrapper(folder: &Path, name: &str, port: u16, end: &str) -> Startable {
        use std::os::unix::fs::PermissionsExt;
        let mut model = model(name, port, "ollama");
        let test = model.server.program.clone().unwrap();
        let program = folder.join(name);
        let script = format!("#!/bin/sh\n'{test}' --exact tests::fake_server --nocapture {end}\n");
        fs::write(&program, script).unwrap();
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
        model.server.program = Some(program.display().to_string());
        model.server.args = Vec::new();
        model
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn models_share_a_server_that_has_many() {
        use LocalState::{Running, Stopped};
        let folder = tempfile::tempdir().unwrap();
        let servers = LocalServers::new(folder.path().join("local"));
        let small = wrapper(folder.path(), "ollama", free_port(), "\nexit");
        let named = |name: &str| Startable {
            name: name.into(),
            ..small.clone()
        };
        let models = [named("small"), named("other")];
        servers.start(&models[0], &[]).await.unwrap();
        let status = wait_for(&servers, &models, [Running, Running]).await;
        assert!(status[0].offers.is_none());
        let offers = ["small:latest", "big:7b"].map(String::from).to_vec();
        assert_eq!(status[1].offers, Some(offers));
        let started = servers.started();
        servers.start(&models[1], &[]).await.unwrap();
        let port = port(&small.url).unwrap();
        assert_eq!(servers.started()[&port].pid, started[&port].pid);
        // Someone else could have started it too.
        let other = LocalServers::new(folder.path().join("other"));
        wait_for(&other, &models, [Running, Running]).await;
        other.start(&models[0], &[]).await.unwrap();
        assert!(other.started().is_empty());
        // The server is a child of the program.
        servers.stop(&models[1]).await.unwrap();
        wait_for(&servers, &models, [Stopped, Stopped]).await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_command_can_end_before_its_server() {
        use LocalState::{Running, Stopped};
        let folder = tempfile::tempdir().unwrap();
        let servers = LocalServers::new(folder.path().join("local"));
        let pid = folder.path().join("pid");
        let end = format!("& echo $! > '{}'", pid.display());
        let mut model = wrapper(folder.path(), "launcher", free_port(), &end);
        let stop = format!("kill $(cat '{}')", pid.display());
        model.server.stop = ["sh".into(), "-c".into(), stop].into();
        model.model = Some("big:7b".into());
        let models = [model.clone(), model];
        servers.start(&models[0], &[]).await.unwrap();
        wait_for(&servers, &models, [Running, Running]).await;
        while servers.started().values().all(|own| !own.answered) {
            servers.status(&models).await;
        }
        servers.stop(&models[0]).await.unwrap();
        let status = wait_for(&servers, &models, [Stopped, Stopped]).await;
        assert_eq!(status[0].problem, None);
    }

    #[tokio::test]
    async fn only_started_servers_are_stopped_together() {
        use LocalState::{Running, Stopped};
        let folder = tempfile::tempdir().unwrap();
        let servers = LocalServers::new(folder.path().join("local"));
        let other = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = free_port();
        let models = [model("own", port, "own"), model("b", port, "b")];
        servers.start(&models[0], &[]).await.unwrap();
        wait_for(&servers, &models, [Running, Stopped]).await;
        // Another process of Pony, such as the next one after a crash, knows it too.
        let next = LocalServers::new(folder.path().join("local"));
        next.stop_started().await.unwrap();
        wait_for(&servers, &models, [Stopped, Stopped]).await;
        assert!(next.started().is_empty());
        assert!(TcpListener::bind(other.local_addr().unwrap()).is_err());
    }

    #[tokio::test]
    async fn other_programs_are_not_stopped() {
        let folder = tempfile::tempdir().unwrap();
        let servers = LocalServers::new(folder.path().into());
        // This program has "local" in its name, but not "llama".
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let error = servers
            .start(&model("x", port, "x"), &[])
            .await
            .unwrap_err();
        assert!(error.contains("did not start"), "{error}");
        let far = Startable {
            url: "http://192.168.1.5:8080".into(),
            ..model("x", port, "x")
        };
        assert!(servers.start(&far, &[]).await.is_err());
    }

    #[test]
    fn a_server_is_known_by_its_file() {
        let entry = |name: &str| Startable {
            name: name.into(),
            url: "u".into(),
            model: None,
            server: ServerProgram {
                args: vec!["-m".into(), r"C:\models\a.gguf".into()],
                ..ServerProgram::default()
            },
        };
        let models = [entry("fast"), entry("plain")];
        let props = json!({ "model_path": "C:\\models\\a.gguf" });
        assert_eq!(who(&models, "u", None, Some(&props)), Ok("fast"));
        assert_eq!(who(&models, "u", Some("plain"), Some(&props)), Ok("plain"));
        let other = json!({ "model_path": "/b.gguf" });
        assert_eq!(
            who(&models, "u", Some("plain"), Some(&other)),
            Err("b.gguf".into())
        );
    }

    #[test]
    fn the_graphics_memory_is_read() {
        let gpu = read_gpu("NVIDIA GeForce RTX 4080, 15012, 16376\n").unwrap();
        assert_eq!((gpu.used_mb, gpu.total_mb), (15012, 16376));
        assert!(read_gpu("").is_none());
    }
}

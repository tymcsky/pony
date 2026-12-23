//! Local models: starting and stopping their servers, and finding out which one runs.
//!
//! A server such as llama-server holds one model and takes most of the graphics memory, so models
//! usually share an address and take turns. A server goes on when Pony ends, because loading it
//! again takes a while. Servers that the user started in another way are found by their address.

mod process;
mod script;

use std::{
    collections::{BTreeMap, HashMap},
    fs::{self, File},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::Duration,
};

use pony_protocol::daemon::{Gpu, LocalModel, LocalState, ModelFile};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::{
    process::{Child, Command},
    time::{Instant, sleep},
};

pub use script::read_command;

const PROBE_LIMIT: Duration = Duration::from_secs(3);
/// How long a server has to end, and the system to give its port back.
const STOP_LIMIT: Duration = Duration::from_secs(15);
const MAX_LOG_BYTES: usize = 20_000;
const DEFAULT_PROGRAM: &str = "llama-server";

/// How to start the server of a model.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServerProgram {
    /// `llama-server` if it is missing.
    pub program: Option<String>,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

impl ServerProgram {
    /// The file with the model, which tells which one a server has loaded.
    fn model_file(&self) -> Option<&str> {
        let named = |arg: &&String| ["-m", "--model"].contains(&arg.as_str());
        let at = self.args.iter().position(|arg| named(&arg))?;
        self.args.get(at + 1).map(String::as_str)
    }
}

/// A model that Pony can start.
#[derive(Clone, Debug)]
pub struct Startable {
    pub name: String,
    pub url: String,
    pub server: ServerProgram,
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
}

impl Started {
    async fn runs(&self) -> bool {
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
    /// With what llama-server says about itself. Other servers have no such page.
    Ready(Option<Value>),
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
                Answer::Ready(props.filter(|props| props["model_path"].is_string()))
            }
        }
    }

    /// Notices servers that ended by themselves.
    fn check_children(&self) {
        let ended: Vec<(u16, u32)> = {
            let mut state = self.state.lock().unwrap();
            let children = state.children.iter_mut();
            let ended = children.filter_map(|(port, child)| {
                let pid = child.id().unwrap_or_default();
                let runs = matches!(child.try_wait(), Ok(None));
                (!runs).then_some((*port, pid))
            });
            let ended: Vec<_> = ended.collect();
            for (port, _) in &ended {
                state.children.remove(port);
            }
            ended
        };
        if ended.is_empty() {
            return;
        }
        // Another process of Pony may have stopped it, and started something else there.
        let is_ended = |port: &u16, started: &Started| ended.contains(&(*port, started.pid));
        let started = self.started().into_iter();
        for (_, Started { name, .. }) in started.filter(|(port, own)| is_ended(port, own)) {
            let log = self.log(&name);
            let lines: Vec<_> = log.lines().filter(|line| !line.trim().is_empty()).collect();
            let why = match &lines[lines.len().saturating_sub(6)..] {
                [] => "It ended without saying why.".into(),
                last => last.join("\n"),
            };
            let mut state = self.state.lock().unwrap();
            state.failed.insert(name, why);
        }
        self.change_started(|started| started.retain(|port, own| !is_ended(port, own)));
    }

    /// Forgets servers that another process of Pony started, and that no longer run.
    async fn check_others(&self, silent: &[u16]) {
        for (port, started) in self.started() {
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
            let own = started(&model.url).is_some_and(|started| started.name == model.name);
            let mut info = LocalModel {
                name: model.name.clone(),
                url: model.url.clone(),
                state: LocalState::Stopped,
                context: None,
                slots: None,
                instead: None,
                problem: None,
            };
            match &answers[model.url.as_str()] {
                Answer::Nothing | Answer::Loading if own => info.state = LocalState::Starting,
                Answer::Nothing => info.problem = state.failed.get(&model.name).cloned(),
                Answer::Loading => {
                    let other = started(&model.url).map(|started| started.name.clone());
                    info.instead = Some(other.unwrap_or("another model".into()));
                }
                Answer::Ready(props) => {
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
        port(url).is_err() || matches!(self.ask(url).await, Answer::Ready(_))
    }

    /// Starts the server of a model, in place of the one that is at its address. Returns once the
    /// program runs. Loading the model takes longer, which [`LocalServers::status`] shows. If the
    /// model is loading already, that goes on. The server does not see the variables in `hidden`.
    pub async fn start(&self, model: &Startable, hidden: &[String]) -> Result<(), String> {
        let port = port(&model.url)?;
        let _changing = self.changing.lock().await;
        let _lock = self.lock().await?;
        self.check_children();
        if let Some(started) = self.started().get(&port)
            && started.name == model.name
            && started.runs().await
            && !matches!(self.ask(&model.url).await, Answer::Ready(_))
        {
            return Ok(());
        }
        let program = model.server.program.as_deref().unwrap_or(DEFAULT_PROGRAM);
        let path = which::which(program)
            .map_err(|_| format!("There is no program {program}. Choose where it is."))?;
        if let Some(file) = model.server.model_file()
            && Path::new(file).is_absolute()
            && !Path::new(file).is_file()
        {
            return Err(format!("There is no file {file}."));
        }
        self.end(port).await?;
        let broken = |error: std::io::Error| format!("Cannot start {program}: {error}");
        fs::create_dir_all(&self.folder).map_err(broken)?;
        let log = File::create(self.log_file(&model.name)).map_err(broken)?;
        let mut command = Command::new(&path);
        for name in hidden {
            command.env_remove(name);
        }
        command
            .args(&model.server.args)
            .envs(&model.server.env)
            .stdin(Stdio::null())
            .stdout(log.try_clone().map_err(broken)?)
            .stderr(log);
        if let Some(folder) = path.parent().filter(|folder| folder.is_dir()) {
            command.current_dir(folder);
        }
        process::detach(&mut command);
        let child = command.spawn().map_err(broken)?;
        let started = Started {
            name: model.name.clone(),
            pid: child.id().unwrap_or_default(),
            program: file_name(&path.to_string_lossy()).into(),
        };
        self.change_started(|all| drop(all.insert(port, started)));
        let mut state = self.state.lock().unwrap();
        state.failed.remove(&model.name);
        state.children.insert(port, child);
        Ok(())
    }

    /// Stops the server at this address, whoever started it.
    pub async fn stop(&self, url: &str) -> Result<(), String> {
        let port = port(url)?;
        let _changing = self.changing.lock().await;
        let _lock = self.lock().await?;
        self.end(port).await
    }

    async fn end(&self, port: u16) -> Result<(), String> {
        let own = self.started().remove(&port);
        self.change_started(|started| drop(started.remove(&port)));
        let child = self.state.lock().unwrap().children.remove(&port);
        if let Some(mut child) = child {
            // It may not listen yet.
            if let Some(pid) = child.id() {
                process::end(pid).await?;
            }
            let _ = tokio::time::timeout(STOP_LIMIT, child.wait()).await;
        } else if let Some(own) = &own
            && own.runs().await
        {
            // Another process of Pony started it.
            process::end(own.pid).await?;
        }
        let deadline = Instant::now() + STOP_LIMIT;
        let mut asked = None;
        while let Some(owner) = process::listening(port).await? {
            let is_model = owner.name.to_lowercase().contains("llama")
                || own.as_ref().is_some_and(|own| own.pid == owner.pid);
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
    // Two entries can have the same model with different options.
    if let Some(name) = started
        && (loaded.is_none()
            || models
                .iter()
                .any(|model| model.name == name && same(&model)))
    {
        return Ok(name);
    }
    let found = models.iter().find(same).map(|model| model.name.as_str());
    found.ok_or_else(|| loaded.unwrap_or("another server").to_owned())
}

fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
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
        env,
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
            let _ = stream.read(&mut [0; 4096]);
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
            server: ServerProgram {
                program: Some(env::current_exe().unwrap().display().to_string()),
                args: args.map(String::from).to_vec(),
                env: env.map(|(name, value)| (name.to_owned(), value)).into(),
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
        later.stop(&models[1].url).await.unwrap();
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
                return second.stop(&models[1].url).await.unwrap();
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

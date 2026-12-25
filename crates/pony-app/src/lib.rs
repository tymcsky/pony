//! What the desktop app does behind its window.
//!
//! The interface sends requests, a method with parameters, and gets notifications. What concerns
//! sessions goes on to Pony's background process. Changes, files and terminals of a project are
//! answered here. Nothing in this crate knows about windows, so that another client, such as a
//! phone, can be served the same way.

mod awake;
mod editors;

use std::{
    collections::HashMap,
    env,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::Context;
use awake::Awake;
use pony_daemon::{Client, ConnectError, Incoming, Program};
use pony_protocol::daemon::Request;
use pony_tools::paths;
use pony_workspace::{Command, Event, Scope, Size, Terminals, Workspace};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::sync::{Notify, watch};

/// How long to wait before the background process is tried again.
const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LAST_PAUSE: Duration = Duration::from_secs(30);
/// How many files a search returns.
const MAX_FOUND: usize = 60;

type Listener = Arc<dyn Fn(Value) + Send + Sync>;

#[derive(Clone)]
enum Connection {
    /// Nothing was tried yet.
    Starting,
    Ready(Client),
    Lost {
        error: String,
        /// Whether another version of the process runs, so that stopping it can help.
        other_version: bool,
    },
}

pub struct App {
    home: PathBuf,
    program: Program,
    notify: Listener,
    connection: Arc<watch::Sender<Connection>>,
    /// Ends the pause before the next try.
    again: Arc<Notify>,
    /// Whether something keeps up the connection already.
    connecting: Mutex<bool>,
    awake: Arc<Awake>,
    terminals: Terminals,
    open: Arc<Mutex<HashMap<String, TerminalInfo>>>,
}

#[derive(Clone, Debug, Serialize)]
struct TerminalInfo {
    terminal_id: String,
    /// The project it belongs to.
    cwd: String,
    title: String,
}

#[derive(Deserialize)]
struct Project {
    cwd: PathBuf,
    /// A file or folder in the project.
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct Terminal {
    terminal_id: String,
}

/// The folder with Pony's settings and sessions.
fn home_folder() -> anyhow::Result<PathBuf> {
    if let Some(home) = env::var_os("PONY_HOME").filter(|value| !value.is_empty()) {
        return Ok(home.into());
    }
    let user = dirs::home_dir().context("cannot find your home folder")?;
    Ok(user.join(".pony"))
}

/// Starts the background process if it does not run, so that phones find it without the app.
pub async fn start_background(program: PathBuf) -> anyhow::Result<()> {
    Client::connect(&home_folder()?, &Program::new(program), "sign-in").await?;
    Ok(())
}

impl App {
    /// `program` is the path of `pony`, which holds the sessions. `notify` gets everything that
    /// the interface has not asked for.
    pub fn new(
        program: PathBuf,
        notify: impl Fn(Value) + Send + Sync + 'static,
    ) -> anyhow::Result<Self> {
        Self::with_home(&home_folder()?, program, notify)
    }

    pub fn with_home(
        home: &Path,
        program: PathBuf,
        notify: impl Fn(Value) + Send + Sync + 'static,
    ) -> anyhow::Result<Self> {
        std::fs::create_dir_all(home)
            .with_context(|| format!("cannot create the folder {}", home.display()))?;
        let notify: Listener = Arc::new(notify);
        let open: Arc<Mutex<HashMap<String, TerminalInfo>>> = Arc::default();
        let (tell, listed) = (notify.clone(), open.clone());
        let terminals = Terminals::new(move |event| {
            if let Event::Exited { terminal_id, .. } = &event {
                listed.lock().unwrap().remove(terminal_id);
            }
            tell(json!({ "method": "terminal", "params": event }));
        });
        let home = paths::canonical(home)?;
        Ok(App {
            awake: Arc::new(Awake::new(&home)),
            home,
            program: Program::new(program),
            notify,
            connection: Arc::new(watch::Sender::new(Connection::Starting)),
            again: Arc::default(),
            connecting: Mutex::new(false),
            terminals,
            open,
        })
    }

    /// Connects to the background process and keeps the connection up from then on. Returns once
    /// it is there, or once the first try has failed.
    pub async fn connect(&self) -> Result<(), String> {
        if !std::mem::replace(&mut self.connecting.lock().unwrap(), true) {
            tokio::spawn(keep_connected(
                self.home.clone(),
                self.program.clone(),
                self.connection.clone(),
                self.again.clone(),
                self.notify.clone(),
            ));
            let awake = self.awake.clone();
            tokio::spawn(async move { awake.start().await });
        }
        self.client().await.map(drop)
    }

    async fn client(&self) -> Result<Client, String> {
        let mut connection = self.connection.subscribe();
        let tried = connection.wait_for(|connection| !matches!(connection, Connection::Starting));
        match &*tried.await.map_err(|error| error.to_string())? {
            Connection::Ready(client) => Ok(client.clone()),
            Connection::Lost { error, .. } => Err(error.clone()),
            Connection::Starting => unreachable!("this was waited for"),
        }
    }

    /// Answers a request of the interface. The errors are messages for the user.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let (area, name) = method.split_once('/').unwrap_or_default();
        match area {
            "sessions" | "projects" | "project" | "settings" | "local" | "phones" | "pulls"
            | "schedule" => {
                let request = json!({ "method": method, "params": params });
                let request: Request = parse(request)?;
                self.client().await?.call(&request).await
            }
            "daemon" => self.daemon(name).await,
            "workspace" => {
                let name = name.to_owned();
                // These wait for the disk.
                let work = tokio::task::spawn_blocking(move || workspace(&name, params));
                work.await.map_err(|error| error.to_string())?
            }
            "editor" => {
                let name = name.to_owned();
                let work = tokio::task::spawn_blocking(move || editor(&name, params));
                work.await.map_err(|error| error.to_string())?
            }
            "terminal" => self.terminal(name, params),
            "awake" => self.awake(name, params).await,
            _ => Err(unknown(method)),
        }
    }

    async fn awake(&self, method: &str, params: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Enable {
            enabled: bool,
        }
        match method {
            "status" => Ok(json!(self.awake.status().await)),
            "enable" => {
                let Enable { enabled } = parse(params)?;
                Ok(json!(self.awake.enable(enabled).await?))
            }
            _ => Err(unknown(method)),
        }
    }

    async fn daemon(&self, method: &str) -> Result<Value, String> {
        match method {
            "retry" => {}
            // Only offered if another version runs, because this stops all work.
            "restart" => {
                let other = matches!(
                    &*self.connection.borrow(),
                    Connection::Lost {
                        other_version: true,
                        ..
                    }
                );
                if other {
                    Client::stop(&self.home).await?;
                }
            }
            _ => return Err(unknown(method)),
        }
        self.again.notify_one();
        Ok(Value::Null)
    }

    /// The full path of something in a project.
    pub fn file(&self, cwd: &str, path: &str) -> Result<PathBuf, String> {
        Workspace::open(Path::new(cwd))?.resolve(path)
    }

    fn terminal(&self, method: &str, params: Value) -> Result<Value, String> {
        #[derive(Deserialize)]
        struct Open {
            cwd: String,
            #[serde(default)]
            folder: String,
            #[serde(flatten)]
            size: Size,
            title: Option<String>,
            command: Option<Command>,
        }
        #[derive(Deserialize)]
        struct Write {
            terminal_id: String,
            text: String,
        }
        #[derive(Deserialize)]
        struct Resize {
            terminal_id: String,
            #[serde(flatten)]
            size: Size,
        }
        match method {
            "open" => {
                let new: Open = parse(params)?;
                let folder = self.file(&new.cwd, &new.folder)?;
                // The lock makes sure that it is listed before it can end.
                let mut open = self.open.lock().unwrap();
                let terminal_id = self.terminals.open(&folder, new.size, new.command)?;
                let info = TerminalInfo {
                    terminal_id: terminal_id.clone(),
                    cwd: new.cwd,
                    title: new.title.unwrap_or_else(|| "Terminal".into()),
                };
                open.insert(terminal_id, info.clone());
                Ok(json!(info))
            }
            "list" => {
                let open = self.open.lock().unwrap();
                let mut open: Vec<_> = open.values().collect();
                open.sort_by_key(|info| info.terminal_id.parse::<u64>().unwrap_or(0));
                Ok(json!(open))
            }
            "attach" => {
                let Terminal { terminal_id } = parse(params)?;
                Ok(json!(self.terminals.attach(&terminal_id)?))
            }
            "write" => {
                let Write { terminal_id, text } = parse(params)?;
                self.terminals.write(&terminal_id, &text)?;
                Ok(Value::Null)
            }
            "resize" => {
                let Resize { terminal_id, size } = parse(params)?;
                self.terminals.resize(&terminal_id, size)?;
                Ok(Value::Null)
            }
            "close" => {
                let Terminal { terminal_id } = parse(params)?;
                self.terminals.close(&terminal_id);
                Ok(Value::Null)
            }
            _ => Err(unknown(method)),
        }
    }
}

fn unknown(method: &str) -> String {
    format!("The app does not know {method}.")
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, String> {
    serde_json::from_value(params).map_err(|error| format!("The request has a mistake: {error}"))
}

fn workspace(method: &str, params: Value) -> Result<Value, String> {
    let Project { cwd, path } = parse(params.clone())?;
    let project = Workspace::open(&cwd)?;
    let text = |name: &str| params[name].as_str().unwrap_or_default();
    Ok(match method {
        "changes" => {
            let scope: Scope = parse(params["scope"].clone())?;
            json!(project.changes(scope)?)
        }
        "list" => json!(project.list(&path)?),
        "read" => json!(project.read(&path)?),
        "write" => json!(project.write(&path, text("text"), text("version"))?),
        "find" => json!(project.find(text("query"), MAX_FOUND)),
        "launches" => json!(project.launches()?),
        _ => return Err(unknown(method)),
    })
}

fn editor(method: &str, params: Value) -> Result<Value, String> {
    #[derive(Deserialize)]
    struct Open {
        cwd: PathBuf,
        path: String,
        #[serde(default)]
        line: Option<u32>,
        editor: String,
    }
    match method {
        "list" => Ok(json!(editors::installed())),
        "open" => {
            let wanted: Open = parse(params)?;
            let project = Workspace::open(&wanted.cwd)?;
            let file = project.resolve(&wanted.path)?;
            editors::open(&wanted.editor, project.root(), &file, wanted.line)?;
            Ok(Value::Null)
        }
        _ => Err(unknown(method)),
    }
}

async fn keep_connected(
    home: PathBuf,
    program: Program,
    connection: Arc<watch::Sender<Connection>>,
    again: Arc<Notify>,
    notify: Listener,
) {
    let tell = |params: Value| notify(json!({ "method": "connection", "params": params }));
    let mut pause = FIRST_PAUSE;
    loop {
        match Client::connect(&home, &program, "desktop").await {
            Ok((client, _, mut incoming)) => {
                pause = FIRST_PAUSE;
                connection.send_replace(Connection::Ready(client));
                tell(json!({ "connected": true }));
                while let Some(Incoming::Notification(notification)) = incoming.recv().await {
                    notify(json!(notification));
                }
                let error = "The background process has ended.".to_owned();
                tell(json!({ "connected": false, "error": error }));
                connection.send_replace(Connection::Lost {
                    error,
                    other_version: false,
                });
            }
            Err(error) => {
                let other_version = matches!(error, ConnectError::Refused(_));
                let error = sentence(&error.to_string());
                tell(json!({
                    "connected": false,
                    "error": error,
                    "other_version": other_version,
                }));
                connection.send_replace(Connection::Lost {
                    error,
                    other_version,
                });
            }
        }
        tokio::select! {
            () = tokio::time::sleep(pause) => pause = (pause * 2).min(LAST_PAUSE),
            () = again.notified() => {}
        }
    }
}

fn sentence(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters.next().map(|first| first.to_uppercase().to_string());
    let end = if text.ends_with(['.', '!', '?']) {
        ""
    } else {
        "."
    };
    format!("{}{}{end}", first.unwrap_or_default(), letters.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn app() -> (tempfile::TempDir, App, mpsc::Receiver<Value>) {
        let folder = tempfile::tempdir().unwrap();
        let (sender, receiver) = mpsc::channel();
        let notify = move |notification| {
            let _ = sender.send(notification);
        };
        let nothing = folder.path().join("there-is-no-pony");
        let app = App::with_home(&folder.path().join("home"), nothing, notify).unwrap();
        (folder, app, receiver)
    }

    #[tokio::test]
    async fn files_and_changes_work_without_the_background_process() {
        let (folder, app, _) = app();
        std::fs::write(folder.path().join("a.txt"), "a").unwrap();
        let cwd = folder.path();
        let read = app
            .call("workspace/read", json!({ "cwd": cwd, "path": "a.txt" }))
            .await
            .unwrap();
        assert_eq!(read["text"], "a");
        let changes = json!({ "cwd": cwd, "scope": "uncommitted" });
        let changes = app.call("workspace/changes", changes).await.unwrap();
        assert_eq!(changes["repository"], false);
        let outside = json!({ "cwd": cwd, "path": "../a.txt" });
        assert!(app.call("workspace/read", outside).await.is_err());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_opens_in_the_program_that_the_user_chose() {
        use std::os::unix::fs::PermissionsExt;

        let (folder, app, _) = app();
        // Nothing in a name may count as a command.
        let name = "a $(touch oops); b.txt";
        std::fs::write(folder.path().join(name), "a").unwrap();
        let editor = folder.path().join("nvim");
        let told = folder.path().join("told");
        let script = "#!/bin/sh\nfor one; do echo \"$one\"; done > told.new\nmv told.new told\n";
        std::fs::write(&editor, script).unwrap();
        std::fs::set_permissions(&editor, PermissionsExt::from_mode(0o755)).unwrap();
        let open = |path: &str| {
            let params =
                json!({ "cwd": folder.path(), "path": path, "line": 3, "editor": &editor });
            app.call("editor/open", params)
        };
        open(name).await.unwrap();
        for _ in 0..500 {
            if told.exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let file = paths::canonical(folder.path()).unwrap().join(name);
        let expected = format!("+3\n{}\n", file.display());
        assert_eq!(std::fs::read_to_string(told).unwrap(), expected);
        assert!(open("missing.txt").await.is_err());
        assert!(open("../outside.txt").await.is_err());
    }

    #[tokio::test]
    async fn a_background_process_that_does_not_start_is_reported() {
        let (_folder, app, notifications) = app();
        let error = app.connect().await.unwrap_err();
        assert!(error.starts_with("Cannot start the background process"));
        let told = notifications.recv().unwrap();
        assert_eq!(told["method"], "connection");
        assert_eq!(told["params"]["connected"], false);
        assert_eq!(app.call("sessions/list", json!({})).await, Err(error));
    }

    #[tokio::test]
    async fn the_interface_cannot_stop_the_background_process() {
        let (_folder, app, _) = app();
        for method in ["shutdown", "hello", "daemon/stop"] {
            let error = app.call(method, json!({})).await.unwrap_err();
            assert!(error.contains("does not know"), "{error}");
        }
    }

    #[tokio::test]
    async fn terminals_are_listed_until_they_end() {
        let (folder, app, notifications) = app();
        let open = json!({ "cwd": folder.path(), "cols": 80, "rows": 24, "title": "one" });
        let terminal = app.call("terminal/open", open).await.unwrap();
        let list = app.call("terminal/list", json!({})).await.unwrap();
        assert_eq!(list, json!([terminal]));
        app.call("terminal/close", terminal).await.unwrap();
        let ended = |told: &Value| told["params"]["type"] == "exited";
        let limit = Duration::from_secs(30);
        while !ended(&notifications.recv_timeout(limit).unwrap()) {}
        let list = app.call("terminal/list", json!({})).await.unwrap();
        assert_eq!(list, json!([]));
    }
}

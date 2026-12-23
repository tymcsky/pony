use std::{
    collections::HashMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io,
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use pony_protocol::{
    Command, Effort, Mode,
    daemon::{Missed, Notification, PROTOCOL, ProjectInfo, Request, SessionInfo, Welcome},
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
        oneshot,
    },
    time::Instant,
};

use crate::{build_of, folder, socket};

/// How long the process can take to start or to end.
const START_TIME: Duration = Duration::from_secs(20);
const POLL: Duration = Duration::from_millis(50);

#[derive(Debug, thiserror::Error)]
pub enum ConnectError {
    #[error("the background process does not run")]
    NotRunning,
    #[error("cannot start the background process: {0}")]
    Start(io::Error),
    #[error("the background process did not start. {0} may say why")]
    Silent(PathBuf),
    #[error("{0}")]
    Refused(String),
}

/// How the background process is started.
#[derive(Clone, Debug)]
pub struct Program {
    pub path: PathBuf,
    pub args: Vec<OsString>,
}

impl Program {
    /// `path` is the `pony` program.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Program {
            path: path.into(),
            args: vec!["daemon".into(), "run".into()],
        }
    }
}

/// What comes without having been asked for.
#[derive(Clone, Debug)]
pub enum Incoming {
    Notification(Box<Notification>),
    /// The connection is lost, and nothing else will come. Connect again, and subscribe with the
    /// number of the last event that arrived.
    Disconnected,
}

type Pending = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>>;

/// A connection to the background process. The errors are messages for the user.
#[derive(Clone)]
pub struct Client {
    sender: UnboundedSender<String>,
    /// `None` once the connection is lost.
    pending: Pending,
    next: Arc<Mutex<u64>>,
}

impl Client {
    /// Connects, and starts the process first if it does not run. `name` says what the client is. A
    /// process of an older version of the same program is replaced, unless it is busy.
    pub async fn connect(
        home: &Path,
        program: &Program,
        name: &str,
    ) -> Result<(Self, Welcome, UnboundedReceiver<Incoming>), ConnectError> {
        if let Ok((client, welcome, incoming)) = Self::connect_running(home, name).await {
            let is_old = welcome.program == program.path
                && welcome.build != build_of(&program.path)
                && !welcome.busy;
            if !is_old {
                return Ok((client, welcome, incoming));
            }
            let ended = Self::wait_for_end(home);
            let _ = client.shutdown().await;
            ended.await;
        }
        let deadline = Instant::now() + START_TIME;
        // Only one client starts it. With two, the slower process could take over after a stop.
        let starting = starting(home).map_err(ConnectError::Start)?;
        let mut started = false;
        loop {
            let connection = Self::connect_running(home, name).await;
            if matches!(connection, Err(ConnectError::NotRunning))
                && !started
                && starting.try_lock().is_ok()
            {
                // The client that had the lock before may have been successful just now.
                started = true;
                if socket::connect(home).await.is_err() {
                    start(home, program).map_err(ConnectError::Start)?;
                }
                continue;
            }
            match connection {
                Err(ConnectError::NotRunning) if Instant::now() < deadline => {
                    tokio::time::sleep(POLL).await;
                }
                Err(ConnectError::NotRunning) => {
                    return Err(ConnectError::Silent(folder(home).join("log")));
                }
                result => return result,
            }
        }
    }

    /// Connects to a process that already runs.
    pub async fn connect_running(
        home: &Path,
        name: &str,
    ) -> Result<(Self, Welcome, UnboundedReceiver<Incoming>), ConnectError> {
        let (client, incoming) = Self::connect_silently(home).await?;
        let hello = Request::Hello {
            protocol: PROTOCOL,
            client: name.into(),
        };
        let welcome = client.call(&hello).await.map_err(ConnectError::Refused)?;
        Ok((client, welcome, incoming))
    }

    /// Ends a process that runs, whatever its version is. Returns whether there was one.
    pub async fn stop(home: &Path) -> Result<bool, String> {
        let Ok((client, _incoming)) = Self::connect_silently(home).await else {
            return Ok(false);
        };
        let ended = Self::wait_for_end(home);
        client.shutdown().await?;
        match ended.await {
            true => Ok(true),
            false => Err("The background process still saves its work.".into()),
        }
    }

    /// Waits until the process that runs now has ended. Another one can have taken its place.
    fn wait_for_end(home: &Path) -> impl Future<Output = bool> + use<> {
        let address = folder(home).join("address");
        let old = fs::read_to_string(&address).ok();
        async move {
            let deadline = Instant::now() + START_TIME;
            while old.is_some() && fs::read_to_string(&address).ok() == old {
                if Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(POLL).await;
            }
            true
        }
    }

    async fn connect_silently(
        home: &Path,
    ) -> Result<(Self, UnboundedReceiver<Incoming>), ConnectError> {
        let stream = socket::connect(home).await;
        let stream = stream.map_err(|_| ConnectError::NotRunning)?;
        let (reader, mut writer) = tokio::io::split(stream);
        let (sender, mut lines) = unbounded_channel::<String>();
        let (events, incoming) = unbounded_channel();
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let write = tokio::spawn(async move {
            while let Some(line) = lines.recv().await {
                if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err()
                {
                    break;
                }
            }
            let _ = writer.shutdown().await;
        });
        let waiting = pending.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(reader).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let Ok(message) = serde_json::from_str::<Value>(&line) else {
                    break;
                };
                receive(message, &waiting, &events);
            }
            // Whoever still waits gets an error, because its channel is dropped.
            waiting.lock().unwrap().take();
            let _ = events.send(Incoming::Disconnected);
            write.abort();
        });
        let client = Client {
            sender,
            pending,
            next: Arc::default(),
        };
        Ok((client, incoming))
    }

    /// Sends a request and waits for the answer, whose type is described at the request.
    pub async fn call<T: DeserializeOwned>(&self, request: &Request) -> Result<T, String> {
        let answer = self.request(request)?.await;
        let answer = answer.map_err(|_| "The background process has ended.".to_owned())??;
        serde_json::from_value(answer).map_err(|error| error.to_string())
    }

    /// Sends a request. It is on its way when this returns.
    fn request(
        &self,
        request: &Request,
    ) -> Result<oneshot::Receiver<Result<Value, String>>, String> {
        let gone = || "The background process has ended.".to_owned();
        let (sender, receiver) = oneshot::channel();
        let id = {
            let mut next = self.next.lock().unwrap();
            *next += 1;
            *next
        };
        let mut pending = self.pending.lock().unwrap();
        pending.as_mut().ok_or_else(gone)?.insert(id, sender);
        let mut message = json!(request);
        message["jsonrpc"] = "2.0".into();
        message["id"] = id.into();
        let sent = self.sender.send(format!("{message}\n"));
        sent.map_err(|_| gone())?;
        Ok(receiver)
    }

    pub async fn list(&self, cwd: Option<PathBuf>) -> Result<Vec<SessionInfo>, String> {
        self.call(&Request::List { cwd }).await
    }

    pub async fn start(
        &self,
        cwd: PathBuf,
        model: Option<String>,
        effort: Option<Effort>,
        mode: Option<Mode>,
    ) -> Result<SessionInfo, String> {
        self.call(&Request::Start {
            cwd,
            model,
            effort,
            mode,
            copy: false,
            project: None,
        })
        .await
    }

    pub async fn open(&self, session_id: &str) -> Result<SessionInfo, String> {
        let session_id = session_id.into();
        self.call(&Request::Open { session_id }).await
    }

    /// Returns the events after `after`. Later ones come as notifications.
    pub async fn subscribe(&self, session_id: &str, after: u64) -> Result<Missed, String> {
        let session_id = session_id.into();
        self.call(&Request::Subscribe { session_id, after }).await
    }

    /// Sends a command without waiting. If it cannot be delivered, the connection is lost, which
    /// [`Incoming::Disconnected`] tells.
    pub fn send(&self, session_id: &str, command: Command) {
        let session_id = session_id.into();
        let _ = self.request(&Request::Send {
            session_id,
            command,
        });
    }

    pub async fn close(&self, session_id: &str) -> Result<(), String> {
        let session_id = session_id.into();
        self.call(&Request::Close { session_id }).await
    }

    pub async fn project(&self, cwd: PathBuf) -> Result<ProjectInfo, String> {
        self.call(&Request::Project { cwd }).await
    }

    pub async fn shutdown(&self) -> Result<(), String> {
        self.call(&Request::Shutdown {}).await
    }
}

fn receive(message: Value, pending: &Pending, events: &UnboundedSender<Incoming>) {
    if let Some(id) = message["id"].as_u64() {
        let waiting = pending.lock().unwrap().as_mut().and_then(|p| p.remove(&id));
        let result = match message["error"]["message"].as_str() {
            Some(error) => Err(error.to_owned()),
            None => Ok(message["result"].clone()),
        };
        if let Some(waiting) = waiting {
            let _ = waiting.send(result);
        }
        return;
    }
    // A newer process can have notifications that this client does not know.
    if let Ok(notification) = serde_json::from_value(message) {
        let _ = events.send(Incoming::Notification(Box::new(notification)));
    }
}

/// The file that a client locks while it starts the process.
fn starting(home: &Path) -> io::Result<File> {
    fs::create_dir_all(folder(home))?;
    let mut options = OpenOptions::new();
    options.create(true).truncate(false).write(true);
    options.open(folder(home).join("starting"))
}

fn start(home: &Path, program: &Program) -> io::Result<()> {
    let folder = folder(home);
    fs::create_dir_all(&folder)?;
    let mut log = OpenOptions::new();
    let log = log.create(true).write(true).truncate(true);
    let log = log.open(folder.join("log"))?;
    let mut process = Process::new(&program.path);
    process
        .args(&program.args)
        .env("PONY_HOME", home)
        // A folder that is in use cannot be deleted on Windows.
        .current_dir(home)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Ctrl+C in the terminal, and closing it, are not meant for this process.
        // SAFETY: setsid is safe to call between fork and exec.
        unsafe {
            process.pre_exec(|| {
                nix::unistd::setsid()?;
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
        /// It gets a console that nobody sees. Without one, each command would open a window.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        process.creation_flags(CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW);
    }
    let mut child = process.spawn()?;
    // Another process may have been faster. Then this one ends at once.
    std::thread::spawn(move || child.wait());
    Ok(())
}

//! Starts a browser without a window, and talks to it with the Chrome DevTools Protocol.
//!
//! It is the Chrome, Edge or Chromium that is installed, with an empty profile of its own, so
//! nothing of the user's browser can be seen, such as the sites where they are signed in.

use std::{
    collections::HashMap,
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    process::{Child, Command},
    sync::{mpsc, oneshot},
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{Message, protocol::WebSocketConfig},
};

use crate::{Group, proxy};

/// The first start after the computer was turned on can take half a minute on Windows.
const START_TIME: Duration = Duration::from_secs(90);
const CALL_TIME: Duration = Duration::from_secs(20);
const INPUT_TIME: Duration = Duration::from_secs(6);
/// A picture of a large window can have a few megabytes.
const MAX_MESSAGE: usize = 64 * 1024 * 1024;

/// The browser that would be used.
pub fn find() -> Option<PathBuf> {
    if let Some(own) = std::env::var_os("PONY_BROWSER") {
        return Some(own.into());
    }
    let mut places: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        let folders = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"];
        for program in [
            r"Google\Chrome\Application\chrome.exe",
            r"Microsoft\Edge\Application\msedge.exe",
            r"Chromium\Application\chrome.exe",
            r"BraveSoftware\Brave-Browser\Application\brave.exe",
        ] {
            let folders = folders.iter().filter_map(std::env::var_os);
            places.extend(folders.map(|folder| Path::new(&folder).join(program)));
        }
    } else if cfg!(target_os = "macos") {
        for name in [
            "Google Chrome",
            "Microsoft Edge",
            "Chromium",
            "Brave Browser",
        ] {
            places.push(format!("/Applications/{name}.app/Contents/MacOS/{name}").into());
        }
    } else {
        let path = std::env::var_os("PATH").unwrap_or_default();
        for name in [
            "google-chrome-stable",
            "google-chrome",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "brave-browser",
        ] {
            places.extend(std::env::split_paths(&path).map(|folder| folder.join(name)));
        }
    }
    places.into_iter().find(|place| place.is_file())
}

type Answer = Result<Value, String>;
type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Answer>>>>;

/// Something that the browser reports by itself.
pub struct Event {
    pub method: String,
    pub params: Value,
}

/// Sends calls to the page.
#[derive(Clone)]
pub struct Caller {
    next: Arc<AtomicU64>,
    waiting: Waiting,
    sender: mpsc::UnboundedSender<Message>,
    session: Arc<Mutex<Option<String>>>,
}

pub struct Browser {
    pub caller: Caller,
    talk: JoinHandle<()>,
    /// These end the browser, and remove its folder after that.
    group: Option<Group>,
    child: Child,
    profile: Option<TempDir>,
    _proxy: proxy::Proxy,
}

impl Browser {
    /// Starts the browser with one empty page.
    pub async fn start(
        size: (u32, u32),
        site: Option<String>,
    ) -> Result<(Self, mpsc::UnboundedReceiver<Event>), String> {
        let program = find().ok_or(
            "There is no browser to open pages with. Install Chrome, Edge or Chromium, or name one \
             in PONY_BROWSER.",
        )?;
        let cannot = |error: std::io::Error| format!("Cannot start the browser: {error}");
        let proxy = proxy::Proxy::start(site).map_err(cannot)?;
        let profile = tempfile::Builder::new().prefix("pony-browser-").tempdir();
        let profile = profile.map_err(cannot)?;
        // The port is free again when this ends, and the browser takes it right after.
        let port = proxy::free_port().and_then(|listener| listener.local_addr());
        let port = port.map_err(cannot)?.port();
        let mut command = Command::new(&program);
        command.args(arguments(size, port, proxy.port));
        let mut folder = std::ffi::OsString::from("--user-data-dir=");
        folder.push(profile.path());
        command.arg(folder).arg("about:blank");
        // Chrome cannot use its own sandbox as root, which only happens in containers.
        #[cfg(unix)]
        if nix::unistd::geteuid().is_root() {
            command.arg("--no-sandbox");
        }
        #[cfg(unix)]
        command.process_group(0);
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(cannot)?;
        let group = Group::new(&child).map_err(cannot)?;

        let started = Instant::now();
        let address = loop {
            if let Ok(Some(address)) = timeout(Duration::from_secs(2), ask_address(port)).await {
                break address;
            }
            if let Ok(Some(status)) = child.try_wait() {
                return Err(format!("The browser ended at once ({status})."));
            }
            if started.elapsed() > START_TIME {
                return Err("The browser did not start in time.".into());
            }
            sleep(Duration::from_millis(30)).await;
        };
        let config = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let connected = connect_async_with_config(address, Some(config), true).await;
        let (socket, _) =
            connected.map_err(|error| format!("Cannot talk to the browser: {error}"))?;
        let (mut write, mut read) = socket.split();
        let (sender, mut outgoing) = mpsc::unbounded_channel();
        let (events, incoming) = mpsc::unbounded_channel();
        let waiting = Waiting::default();
        let answers = waiting.clone();
        let talk = tokio::spawn(async move {
            loop {
                tokio::select! {
                    message = outgoing.recv() => match message {
                        Some(message) => if write.send(message).await.is_err() { break },
                        None => break,
                    },
                    message = read.next() => match message {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(value) = serde_json::from_str(&text) {
                                receive(value, &answers, &events);
                            }
                        }
                        Some(Ok(_)) => {}
                        Some(Err(_)) | None => break,
                    },
                }
            }
            // Whoever still waits hears that there is no answer.
            answers.lock().unwrap().clear();
        });
        let caller = Caller {
            next: Arc::new(AtomicU64::new(1)),
            waiting,
            sender,
            session: Arc::default(),
        };
        let browser = Browser {
            caller: caller.clone(),
            talk,
            group: Some(group),
            child,
            profile: Some(profile),
            _proxy: proxy,
        };
        let targets = caller.call("Target.getTargets", json!({})).await?;
        let targets = targets["targetInfos"].as_array().cloned();
        let page = targets.unwrap_or_default().into_iter();
        let page = page.into_iter().find(|target| target["type"] == "page");
        let id = match page {
            Some(page) => page["targetId"].clone(),
            None => {
                let page = json!({"url": "about:blank"});
                caller.call("Target.createTarget", page).await?["targetId"].clone()
            }
        };
        let attach = json!({"targetId": id, "flatten": true});
        let attached = caller.call("Target.attachToTarget", attach).await?;
        *caller.session.lock().unwrap() = attached["sessionId"].as_str().map(str::to_owned);
        Ok((browser, incoming))
    }

    pub fn has_ended(&mut self) -> bool {
        self.talk.is_finished() || !matches!(self.child.try_wait(), Ok(None))
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.talk.abort();
        drop(self.group.take());
        let _ = self.child.start_kill();
        // On Windows, the files can only be removed once the browser is really gone.
        if let Some(profile) = self.profile.take() {
            std::thread::spawn(move || {
                for _ in 0..40 {
                    if std::fs::remove_dir_all(profile.path()).is_ok() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
        }
    }
}

/// Asks a browser that is starting where to connect to.
async fn ask_address(port: u16) -> Option<String> {
    let mut stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).await.ok()?;
    let request = format!(
        "GET /json/version HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n"
    );
    stream.write_all(request.as_bytes()).await.ok()?;
    // The browser may leave the connection open, so do not wait for its end.
    let mut answer = Vec::new();
    while stream.read_buf(&mut answer).await.ok()? > 0 {
        let text = String::from_utf8_lossy(&answer);
        let body = text.split_once("\r\n\r\n").map(|(_, body)| body);
        if let Some(value) = body.and_then(|body| serde_json::from_str::<Value>(body).ok()) {
            return value["webSocketDebuggerUrl"].as_str().map(str::to_owned);
        }
    }
    None
}

fn arguments((width, height): (u32, u32), port: u16, proxy: u16) -> Vec<String> {
    let mut arguments: Vec<String> = [
        "--headless=new",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-background-networking",
        "--disable-component-update",
        "--disable-default-apps",
        "--disable-extensions",
        "--disable-sync",
        "--disable-features=Translate,MediaRouter,OptimizationHints,AutofillServerCommunication",
        "--disable-backgrounding-occluded-windows",
        "--disable-renderer-backgrounding",
        "--disable-background-timer-throttling",
        "--metrics-recording-only",
        "--password-store=basic",
        "--use-mock-keychain",
        "--mute-audio",
        "--hide-scrollbars",
        "--force-device-scale-factor=1",
        "--force-color-profile=srgb",
        "--autoplay-policy=no-user-gesture-required",
        // Draw 3D without the graphics card, whose memory a local model may need. It is slower, but
        // looks the same everywhere.
        "--use-gl=angle",
        "--use-angle=swiftshader",
        "--enable-unsafe-swiftshader",
        // Nothing gets out next to the proxy.
        "--force-webrtc-ip-handling-policy=disable_non_proxied_udp",
        "--disable-quic",
        "--dns-prefetch-disable",
    ]
    .map(String::from)
    .to_vec();
    arguments.push(format!("--window-size={width},{height}"));
    arguments.push(format!("--proxy-server=http://127.0.0.1:{proxy}"));
    arguments.push(format!("--remote-debugging-port={port}"));
    arguments
}

fn receive(mut value: Value, waiting: &Waiting, events: &mpsc::UnboundedSender<Event>) {
    if let Some(id) = value["id"].as_u64() {
        let answer = match value["error"]["message"].as_str() {
            Some(message) => Err(message.to_owned()),
            None => Ok(value["result"].take()),
        };
        if let Some(sender) = waiting.lock().unwrap().remove(&id) {
            let _ = sender.send(answer);
        }
    } else if let Some(method) = value["method"].as_str() {
        let _ = events.send(Event {
            method: method.into(),
            params: value["params"].take(),
        });
    }
}

impl Caller {
    pub async fn call(&self, method: &str, params: Value) -> Answer {
        self.call_for(method, params, CALL_TIME).await
    }

    /// Moves the mouse or presses a key, which a page answers at once unless it is stuck.
    pub async fn input(&self, method: &str, params: Value) -> Result<(), String> {
        self.call_for(method, params, INPUT_TIME).await.map(drop)
    }

    /// The error is `TIMED_OUT` if there is no answer in time.
    pub async fn call_for(&self, method: &str, params: Value, limit: Duration) -> Answer {
        let answer = self.start(method, params);
        match timeout(limit, answer).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err("The browser has ended.".into()),
            Err(_) => Err(TIMED_OUT.into()),
        }
    }

    /// Sends a call, whose answer can be waited for.
    pub fn start(&self, method: &str, params: Value) -> oneshot::Receiver<Answer> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let mut message = json!({"id": id, "method": method, "params": params});
        if let Some(session) = &*self.session.lock().unwrap() {
            message["sessionId"] = session.as_str().into();
        }
        let (sender, answer) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, sender);
        let message = Message::text(message.to_string());
        if self.sender.send(message).is_err() {
            self.waiting.lock().unwrap().remove(&id);
        }
        answer
    }
}

pub const TIMED_OUT: &str = "The page does not answer. A script in it may be in an endless loop.";

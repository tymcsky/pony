use std::{
    collections::HashSet,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use iroh::{Endpoint, EndpointId, SecretKey, endpoint::Connection};
use pony_protocol::daemon::{PROTOCOL, SessionInfo};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, BufReader},
    sync::{
        Notify,
        mpsc::{UnboundedSender, unbounded_channel},
    },
    time::timeout,
};

use crate::{
    ALPN, Greeting, Link, MAX_GREETING, Notice, PATIENCE, Reply, endpoint, hex, key_from, link,
    watch::Watch, write_private,
};

const FIRST_PAUSE: Duration = Duration::from_secs(1);
const LAST_PAUSE: Duration = Duration::from_secs(30);
/// How long the phone follows running work with its screen off. This needs the radio all the time.
/// Afterwards it only looks from time to time.
const FOLLOW_TIME: Duration = Duration::from_secs(60 * 60);
/// The identifiers of requests that the interface does not know about.
const HELLO: &str = "phone-hello";
const LIST: &str = "phone-list";

const NOT_CONNECTED: &str = "The phone is not connected to your computer.";

/// What shows the connection to the user.
pub trait Shell: Send + Sync + 'static {
    /// An answer or a notification for the interface, as JSON.
    fn message(&self, text: String);
    fn notice(&self, notice: Notice);
    fn changed(&self, state: State);
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct State {
    /// The name of the computer that the phone is paired with.
    pub computer: Option<String>,
    pub connected: bool,
    pub error: Option<String>,
    /// Whether the phone should keep the connection, also while its screen is off.
    pub follows: bool,
}

/// What the phone keeps. Only the app can read the file.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Saved {
    /// The phone's own key. The computer knows the phone by it.
    key: String,
    computer: Option<Computer>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Computer {
    id: EndpointId,
    name: String,
    /// Where it was last.
    at: Vec<String>,
}

#[derive(Default)]
struct Inner {
    state: State,
    /// Where requests go while there is a connection.
    requests: Option<UnboundedSender<String>>,
    /// The requests of the interface without an answer.
    waiting: HashSet<String>,
    watch: Watch,
    is_visible: bool,
    /// Since when nobody looks at the app.
    hidden_since: Option<Instant>,
    /// How many short visits to the computer go on.
    checks: usize,
    /// How many attempts to pair go on. They use the same endpoint.
    pairings: usize,
    endpoint: Option<Endpoint>,
}

impl Inner {
    fn follows(&self) -> bool {
        let is_recent = |since: Instant| since.elapsed() < FOLLOW_TIME;
        self.watch.is_active() && self.hidden_since.is_none_or(is_recent)
    }

    fn wants_connection(&self) -> bool {
        self.is_visible || self.checks > 0 || self.follows()
    }
}

/// The phone's side of the connection.
pub struct Phone {
    file: PathBuf,
    /// What the user calls the phone.
    name: String,
    shell: Arc<dyn Shell>,
    saved: Mutex<Saved>,
    inner: Mutex<Inner>,
    /// Something changed that [`Phone::run`] has to look at.
    changed: Notify,
    /// It is worth trying again at once.
    hurry: Notify,
    /// The list of sessions has arrived.
    listed: Notify,
}

impl Phone {
    pub fn new(file: PathBuf, name: String, shell: Arc<dyn Shell>) -> Result<Arc<Self>, String> {
        let saved = fs::read_to_string(&file).ok();
        let saved = saved.and_then(|text| serde_json::from_str::<Saved>(&text).ok());
        let saved = saved.filter(|saved| key_from(&saved.key).is_some());
        let phone = Phone {
            file,
            name,
            shell,
            saved: Mutex::new(saved.unwrap_or_else(|| Saved {
                key: hex(&SecretKey::generate().to_bytes()),
                computer: None,
            })),
            inner: Mutex::default(),
            changed: Notify::new(),
            hurry: Notify::new(),
            listed: Notify::new(),
        };
        let computer = phone.saved.lock().unwrap().computer.clone();
        phone.inner.lock().unwrap().state.computer = computer.map(|computer| computer.name);
        Ok(Arc::new(phone))
    }

    pub fn state(&self) -> State {
        self.inner.lock().unwrap().state.clone()
    }

    /// Changes the state, and tells the shell if it is another one now.
    fn change(&self, change: impl FnOnce(&mut Inner)) {
        let state = {
            let mut inner = self.inner.lock().unwrap();
            let before = inner.state.clone();
            change(&mut inner);
            inner.state.follows = inner.state.computer.is_some() && inner.follows();
            (inner.state != before).then(|| inner.state.clone())
        };
        self.changed.notify_one();
        if let Some(state) = state {
            self.shell.changed(state);
        }
    }

    fn save(&self, change: impl FnOnce(&mut Saved)) -> Result<(), String> {
        let mut saved = self.saved.lock().unwrap();
        change(&mut saved);
        let text = serde_json::to_string(&*saved).map_err(|error| error.to_string())?;
        write_private(&self.file, &text)
            .map_err(|error| format!("The phone cannot save the connection: {error}."))
    }

    /// Whether the user looks at the app.
    pub fn set_visible(&self, is_visible: bool) {
        self.change(|inner| {
            inner.is_visible = is_visible;
            inner.hidden_since = (!is_visible).then(Instant::now);
        });
        self.hurry.notify_one();
    }

    /// The phone is in another network now, or was asleep.
    pub async fn network_changed(&self) {
        let endpoint = self.inner.lock().unwrap().endpoint.clone();
        if let Some(endpoint) = endpoint {
            endpoint.network_change().await;
        }
        self.hurry.notify_one();
    }

    /// Visits the computer to see what happened. Returns whether it was reached.
    pub async fn check(&self, limit: Duration) -> bool {
        if self.state().computer.is_none() {
            return false;
        }
        let listed = self.listed.notified();
        tokio::pin!(listed);
        listed.as_mut().enable();
        self.change(|inner| inner.checks += 1);
        self.hurry.notify_one();
        // If it is connected already, the list has to be asked for.
        let _ = self.request(&json!({ "id": LIST, "method": "sessions/list", "params": {} }));
        let done = timeout(limit, listed).await.is_ok();
        self.change(|inner| inner.checks -= 1);
        done
    }

    /// Pairs the phone with the computer that made the link.
    pub async fn pair(&self, text: &str) -> Result<(), String> {
        let link: Link = text.parse()?;
        self.change(|inner| inner.pairings += 1);
        let result = self.pair_with(link).await;
        self.change(|inner| inner.pairings -= 1);
        self.hurry.notify_one();
        result
    }

    async fn pair_with(&self, link: Link) -> Result<(), String> {
        let endpoint = self.endpoint().await?;
        let (id, code) = (link.computer.id, Some(link.code));
        let connection = timeout(PATIENCE, endpoint.connect(link.computer, ALPN)).await;
        let connection = connection
            .map_err(|_| unreachable_text())?
            .map_err(|_| unreachable_text())?;
        let reply = self.greet(&connection, code).await;
        connection.close(0u32.into(), b"paired");
        match reply? {
            Reply::Welcome { computer: name, at } => {
                let shown = name.clone();
                self.save(|saved| saved.computer = Some(Computer { id, name, at }))?;
                self.change(|inner| {
                    inner.watch.clear();
                    inner.state.computer = Some(shown);
                    inner.state.error = None;
                    // The connection to another computer ends.
                    inner.requests = None;
                });
                Ok(())
            }
            _ => Err("This code was used already, or is too old. Make a new one in Pony.".into()),
        }
    }

    /// Forgets the computer. The computer still knows the phone until it is removed there.
    pub async fn unpair(&self) -> Result<(), String> {
        self.save(|saved| {
            saved.computer = None;
            // Nobody can use the pairing again.
            saved.key = hex(&SecretKey::generate().to_bytes());
        })?;
        self.change(|inner| {
            inner.watch.clear();
            inner.requests = None;
            inner.state = State::default();
        });
        // It has the old key.
        self.release().await;
        Ok(())
    }

    /// Answers a request of the interface, or sends it to the computer. The answer comes as a
    /// message. This has to be called in a Tokio runtime.
    pub fn send(self: &Arc<Self>, text: &str) {
        let Ok(request) = serde_json::from_str::<Value>(text) else {
            return;
        };
        let id = &request["id"];
        if let Some("app/state" | "app/pair" | "app/unpair" | "daemon/retry") =
            request["method"].as_str()
        {
            let phone = self.clone();
            tokio::spawn(async move {
                let answer = match phone.own(&request).await {
                    Ok(()) => json!({ "id": request["id"], "result": phone.state() }),
                    Err(message) => json!({ "id": request["id"], "error": { "message": message } }),
                };
                phone.shell.message(answer.to_string());
            });
            return;
        }
        self.inner.lock().unwrap().waiting.insert(id.to_string());
        if self.request(&request).is_err() {
            self.fail(&id.to_string());
        }
    }

    async fn own(&self, request: &Value) -> Result<(), String> {
        match request["method"].as_str() {
            Some("app/pair") => {
                let link = request["params"]["link"].as_str();
                self.pair(link.unwrap_or_default()).await?;
            }
            Some("app/unpair") => self.unpair().await?,
            Some("daemon/retry") => self.hurry.notify_one(),
            _ => {}
        }
        Ok(())
    }

    fn request(&self, request: &Value) -> Result<(), ()> {
        let inner = self.inner.lock().unwrap();
        let requests = inner.requests.as_ref().ok_or(())?;
        requests.send(format!("{request}\n")).map_err(drop)
    }

    /// Answers a request that cannot be answered any more.
    fn fail(&self, id: &str) {
        if self.inner.lock().unwrap().waiting.remove(id) {
            let id: Value = serde_json::from_str(id).unwrap_or_default();
            let error = json!({ "message": NOT_CONNECTED });
            self.shell
                .message(json!({ "id": id, "error": error }).to_string());
        }
    }

    async fn endpoint(&self) -> Result<Endpoint, String> {
        if let Some(endpoint) = &self.inner.lock().unwrap().endpoint {
            return Ok(endpoint.clone());
        }
        let key = key_from(&self.saved.lock().unwrap().key).ok_or("The phone's key is damaged.")?;
        let endpoint = endpoint(key).bind().await;
        let endpoint = endpoint.map_err(|error| format!("The phone cannot connect: {error}."))?;
        let mut inner = self.inner.lock().unwrap();
        // Two at the same time would disturb each other.
        Ok(inner.endpoint.get_or_insert(endpoint).clone())
    }

    async fn greet(&self, connection: &Connection, code: Option<String>) -> Result<Reply, String> {
        let name = self.name.clone();
        let greeting = json!(Greeting { name, code }).to_string();
        let talk = async {
            let (mut send, mut receive) = connection.open_bi().await.ok()?;
            send.write_all(greeting.as_bytes()).await.ok()?;
            send.finish().ok()?;
            let reply = receive.read_to_end(MAX_GREETING).await.ok()?;
            serde_json::from_slice(&reply).ok()
        };
        let reply = timeout(PATIENCE, talk).await.ok().flatten();
        reply.ok_or_else(|| "Your computer did not answer.".into())
    }

    /// Keeps up the connection while it is needed. This never returns.
    pub async fn run(self: Arc<Self>) {
        let mut pause = FIRST_PAUSE;
        loop {
            while !self.wants_connection() {
                self.release().await;
                self.changed.notified().await;
                pause = FIRST_PAUSE;
            }
            let started = Instant::now();
            let result = self.visit().await;
            let waiting: Vec<_> = {
                let mut inner = self.inner.lock().unwrap();
                inner.requests = None;
                inner.waiting.iter().cloned().collect()
            };
            waiting.iter().for_each(|id| self.fail(id));
            self.change(|inner| {
                inner.state.connected = false;
                inner.state.error = result.err();
            });
            self.tell_connection();
            if started.elapsed() > LAST_PAUSE {
                pause = FIRST_PAUSE;
            }
            if self.wants_connection() {
                // A new network, or a look at the app, ends the pause.
                let _ = timeout(pause, self.hurry.notified()).await;
                pause = (pause * 2).min(LAST_PAUSE);
            }
        }
    }

    fn wants_connection(&self) -> bool {
        let inner = self.inner.lock().unwrap();
        inner.state.computer.is_some() && inner.wants_connection()
    }

    /// Without an endpoint, nothing wakes the phone up.
    async fn release(&self) {
        let endpoint = {
            let mut inner = self.inner.lock().unwrap();
            match inner.pairings {
                0 => inner.endpoint.take(),
                _ => None,
            }
        };
        if let Some(endpoint) = endpoint {
            endpoint.close().await;
        }
    }

    fn tell_connection(&self) {
        let params = self.state();
        let text = json!({ "method": "connection", "params": params }).to_string();
        self.shell.message(text);
    }

    /// Connects, and stays until the connection is lost or no longer needed.
    async fn visit(&self) -> Result<(), String> {
        let computer = self.saved.lock().unwrap().computer.clone();
        let computer = computer.ok_or("The phone is not paired.")?;
        let endpoint = self.endpoint().await?;
        let address = link::address(computer.id, &computer.at);
        let connection = timeout(PATIENCE, endpoint.connect(address, ALPN)).await;
        let connection = connection
            .map_err(|_| unreachable_text())?
            .map_err(|_| unreachable_text())?;
        let result = self.talk(&connection, &computer).await;
        connection.close(0u32.into(), b"done");
        result
    }

    async fn talk(&self, connection: &Connection, computer: &Computer) -> Result<(), String> {
        match self.greet(connection, None).await? {
            Reply::Welcome { computer: name, at } => {
                if name != computer.name || at != computer.at {
                    let new = Computer {
                        id: computer.id,
                        name: name.clone(),
                        at,
                    };
                    self.save(|saved| {
                        // The user can have paired another one meanwhile.
                        if saved.computer.as_ref().is_some_and(|old| old.id == new.id) {
                            saved.computer = Some(new);
                        }
                    })?;
                }
            }
            _ => {
                self.unpair().await?;
                return Err("Your computer no longer knows this phone.".into());
            }
        }
        let stream = connection.open_bi().await;
        let (mut send, receive) = stream.map_err(|_| "The connection was lost.")?;
        let (requests, mut outgoing) = unbounded_channel::<String>();
        let hello = json!({ "protocol": PROTOCOL, "client": "phone" });
        for (id, method, params) in [(HELLO, "hello", hello), (LIST, "sessions/list", json!({}))] {
            let request = json!({ "id": id, "method": method, "params": params });
            let _ = requests.send(format!("{request}\n"));
        }
        let mut lines = BufReader::new(receive).lines();
        let read = async {
            while let Ok(Some(line)) = lines.next_line().await {
                self.receive(line, &requests)?;
            }
            Err("The connection was lost.".to_owned())
        };
        let write = async {
            while let Some(line) = outgoing.recv().await {
                if send.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
            Err("The connection was lost.".to_owned())
        };
        tokio::select! {
            result = read => result,
            result = write => result,
            () = self.no_longer_wanted(computer.id) => Ok(()),
        }
    }

    async fn no_longer_wanted(&self, id: EndpointId) {
        loop {
            let is_same = {
                let saved = self.saved.lock().unwrap();
                saved.computer.as_ref().is_some_and(|now| now.id == id)
            };
            if !is_same || !self.wants_connection() {
                return;
            }
            // The time to follow in the background ends without a change.
            let _ = timeout(LAST_PAUSE, self.changed.notified()).await;
        }
    }

    fn receive(&self, line: String, requests: &UnboundedSender<String>) -> Result<(), String> {
        let Ok(mut message) = serde_json::from_str::<Value>(&line) else {
            return Err("The computer sent something that the phone does not understand.".into());
        };
        match message["id"].as_str() {
            Some(HELLO) => {
                if let Some(error) = message["error"]["message"].as_str() {
                    return Err(error.into());
                }
                return Ok(());
            }
            Some(LIST) => {
                let sessions = message["result"].take();
                let sessions: Vec<SessionInfo> =
                    serde_json::from_value(sessions).unwrap_or_default();
                self.see(&sessions);
                let is_first = !self.state().connected;
                self.change(|inner| {
                    inner.requests = Some(requests.clone());
                    inner.state.connected = true;
                    inner.state.error = None;
                });
                if is_first {
                    self.tell_connection();
                }
                self.listed.notify_waiters();
                return Ok(());
            }
            _ => {}
        }
        if message["method"] == "sessions/changed"
            && let Ok(session) = serde_json::from_value(message["params"].take())
        {
            self.see(&[session]);
        }
        if !message["id"].is_null() {
            let id = message["id"].to_string();
            self.inner.lock().unwrap().waiting.remove(&id);
        }
        self.shell.message(line);
        Ok(())
    }

    fn see(&self, sessions: &[SessionInfo]) {
        let mut notices = Vec::new();
        self.change(|inner| {
            notices.extend(sessions.iter().filter_map(|one| inner.watch.see(one)));
        });
        for notice in notices {
            self.shell.notice(notice);
        }
    }
}

fn unreachable_text() -> String {
    "Your computer cannot be reached. It may be off or asleep, or Pony does not run there.".into()
}

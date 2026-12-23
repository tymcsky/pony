use std::{
    collections::HashMap,
    fs,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use iroh::{
    Endpoint, EndpointId, SecretKey, Watcher,
    endpoint::{BindOpts, Connection, Incoming},
};
use pony_daemon::Service;
use pony_protocol::{
    daemon::{PhoneInfo, PhoneLink, PhoneStatus},
    now_ms,
};
use qrcode::{EcLevel, QrCode, types::Color};
use serde::{Deserialize, Serialize};
use tokio::{sync::Semaphore, task::JoinHandle, time::timeout};

use crate::{
    ALPN, Greeting, Link, MAX_GREETING, PATIENCE, Reply, endpoint, hex, key_from, link, relay,
    write_private,
};

/// How long a link can be used.
const LINK_TIME: Duration = Duration::from_secs(5 * 60);
/// How long to wait for a relay before a link is made without one.
const ONLINE_TIME: Duration = Duration::from_secs(6);
/// How long the phones have to hear that the computer goes away.
const CLOSE_TIME: Duration = Duration::from_secs(2);
/// How many strangers can be in the middle of saying who they are.
const MAX_STRANGERS: usize = 16;
const MAX_NAME: usize = 60;

/// Where the computer keeps its key. The errors are messages for the user.
pub trait KeyStore: Send + Sync {
    fn load(&self) -> Result<Option<String>, String>;
    fn save(&self, key: &str) -> Result<(), String>;
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct KnownPhone {
    id: EndpointId,
    name: String,
    paired_ms: u64,
    seen_ms: u64,
}

/// What is kept in the file.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Known {
    enabled: bool,
    /// The same port as last time lets phones in the same network come back without a relay.
    #[serde(default)]
    port: Option<u16>,
    #[serde(default)]
    phones: Vec<KnownPhone>,
}

struct Running {
    endpoint: Endpoint,
    accept: JoinHandle<()>,
}

struct Shared {
    file: PathBuf,
    computer: String,
    known: Mutex<Known>,
    /// The secret of the current link, and when it ends.
    code: Mutex<Option<(String, u64)>>,
    connected: Mutex<HashMap<EndpointId, Connection>>,
    problem: Mutex<Option<String>>,
}

/// Lets paired phones use a [`Service`].
pub struct Host {
    shared: Arc<Shared>,
    keys: Box<dyn KeyStore>,
    running: tokio::sync::Mutex<Option<Running>>,
}

impl Host {
    /// `computer` is the name that phones show.
    pub fn new(home: &Path, computer: String, keys: Box<dyn KeyStore>) -> Self {
        let file = home.join("phones.json");
        let mut problem = None;
        let known = match fs::read_to_string(&file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                problem = Some(format!("{} has a mistake: {error}", file.display()));
                Known::default()
            }),
            Err(_) => Known::default(),
        };
        Host {
            shared: Arc::new(Shared {
                file,
                computer,
                known: Mutex::new(known),
                code: Mutex::default(),
                connected: Mutex::default(),
                problem: Mutex::new(problem),
            }),
            keys,
            running: tokio::sync::Mutex::default(),
        }
    }

    pub fn is_enabled(&self) -> bool {
        self.shared.known.lock().unwrap().enabled
    }

    /// Lets phones connect, if the user has turned that on.
    pub async fn start(&self, service: Arc<dyn Service>) {
        let mut running = self.running.lock().await;
        if running.is_some() || !self.is_enabled() {
            return;
        }
        let started = self.open(service).await;
        *self.shared.problem.lock().unwrap() = started.as_ref().err().cloned();
        *running = started.ok();
    }

    async fn open(&self, service: Arc<dyn Service>) -> Result<Running, String> {
        let key = match self.keys.load()? {
            Some(key) => key_from(&key).ok_or("The saved key of this computer is damaged.")?,
            None => {
                let key = SecretKey::generate();
                self.keys.save(&hex(&key.to_bytes()))?;
                key
            }
        };
        let port = self.shared.known.lock().unwrap().port;
        let endpoint = match bind(&key, port.unwrap_or(0)).await {
            // Another program can have the port by now.
            Err(_) if port.is_some() => bind(&key, 0).await?,
            result => result?,
        };
        let bound = endpoint.bound_sockets();
        let bound = bound.iter().find(|address| address.is_ipv4());
        let bound = bound.map(SocketAddr::port);
        if bound != port {
            self.shared.change(|known| known.port = bound)?;
        }
        let accept = tokio::spawn(accept(endpoint.clone(), self.shared.clone(), service));
        Ok(Running { endpoint, accept })
    }

    /// Tells the phones that the computer goes away, and lets no more of them in.
    pub async fn stop(&self) {
        self.shared.code.lock().unwrap().take();
        if let Some(Running { endpoint, accept }) = self.running.lock().await.take() {
            accept.abort();
            // A phone out of reach does not answer.
            let _ = timeout(CLOSE_TIME, endpoint.close()).await;
        }
        self.shared.connected.lock().unwrap().clear();
    }

    pub async fn enable(&self, enabled: bool, service: Arc<dyn Service>) -> Result<(), String> {
        self.shared.change(|known| known.enabled = enabled)?;
        match enabled {
            true => self.start(service).await,
            false => self.stop().await,
        }
        Ok(())
    }

    pub async fn status(&self) -> PhoneStatus {
        let running = self.running.lock().await;
        let relays = running
            .as_ref()
            .map(|running| running.endpoint.home_relay_status().get());
        let known = self.shared.known.lock().unwrap().clone();
        let connected = self.shared.connected.lock().unwrap();
        let phones = known.phones.into_iter().map(|phone| {
            let connected = connected.contains_key(&phone.id);
            PhoneInfo {
                id: phone.id.to_string(),
                name: phone.name,
                paired_ms: phone.paired_ms,
                seen_ms: if connected { now_ms() } else { phone.seen_ms },
                connected,
            }
        });
        PhoneStatus {
            enabled: known.enabled,
            reachable: relays.is_some_and(|all| all.iter().any(|relay| relay.is_connected())),
            problem: self.shared.problem.lock().unwrap().clone(),
            phones: phones.collect(),
        }
    }

    /// Makes a link for one more phone.
    pub async fn pair(&self) -> Result<PhoneLink, String> {
        let running = self.running.lock().await;
        let Some(Running { endpoint, .. }) = &*running else {
            let problem = self.shared.problem.lock().unwrap().clone();
            return Err(problem.unwrap_or_else(|| "Turn on access from phones first.".into()));
        };
        // With a relay in it, the link also works from another network at once. Right after the start,
        // the computer has not found one yet.
        if relay().as_deref() != Some("off") {
            let _ = timeout(ONLINE_TIME, endpoint.online()).await;
        }
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        let link = Link {
            computer: endpoint.addr(),
            code: hex(&bytes),
        };
        let expires_ms = now_ms() + LINK_TIME.as_millis() as u64;
        *self.shared.code.lock().unwrap() = Some((link.code.clone(), expires_ms));
        let link = link.to_string();
        let code = QrCode::with_error_correction_level(&link, EcLevel::L);
        let code = code.map_err(|error| error.to_string())?;
        let rows = code.to_colors();
        let rows = rows.chunks(code.width()).map(|row| {
            let square = |color: &Color| if *color == Color::Dark { '1' } else { '0' };
            row.iter().map(square).collect()
        });
        Ok(PhoneLink {
            code: rows.collect(),
            link,
            expires_ms,
        })
    }

    pub async fn remove(&self, id: &str) -> Result<(), String> {
        let is_it = |phone: &KnownPhone| phone.id.to_string() == id;
        self.shared
            .change(|known| known.phones.retain(|phone| !is_it(phone)))?;
        let mut connected = self.shared.connected.lock().unwrap();
        connected.retain(|phone, connection| {
            let stays = phone.to_string() != id;
            if !stays {
                connection.close(0u32.into(), b"removed");
            }
            stays
        });
        Ok(())
    }
}

impl Shared {
    fn change<T>(&self, change: impl FnOnce(&mut Known) -> T) -> Result<T, String> {
        let mut known = self.known.lock().unwrap();
        let mut new = known.clone();
        let result = change(&mut new);
        let text = serde_json::to_string_pretty(&new).map_err(|error| error.to_string())?;
        write_private(&self.file, &text)
            .map_err(|error| format!("Cannot write {}: {error}.", self.file.display()))?;
        *known = new;
        Ok(result)
    }

    /// Uses up the current link if `code` is the one in it.
    fn redeem(&self, code: &str) -> bool {
        let mut current = self.code.lock().unwrap();
        let is_right = current.as_ref().is_some_and(|(right, until)| {
            // Takes the same time wherever the first difference is.
            let differs = right
                .bytes()
                .zip(code.bytes())
                .fold(0, |d, (a, b)| d | (a ^ b));
            right.len() == code.len() && differs == 0 && now_ms() < *until
        });
        if is_right {
            *current = None;
        }
        is_right
    }

    /// Decides whether a phone may go on.
    fn check(&self, id: EndpointId, greeting: &Greeting) -> bool {
        let name: String = greeting.name.trim().chars().take(MAX_NAME).collect();
        let name = if name.is_empty() {
            "Phone".into()
        } else {
            name
        };
        let is_new = greeting.code.as_ref().is_some_and(|code| self.redeem(code));
        let is_known = |known: &Known| known.phones.iter().any(|phone| phone.id == id);
        let is_known = is_known(&self.known.lock().unwrap());
        if !is_new && !is_known {
            return false;
        }
        let saved = self.change(|known| {
            let at = known.phones.iter().position(|phone| phone.id == id);
            match at {
                Some(at) => {
                    known.phones[at].name = name;
                    known.phones[at].seen_ms = now_ms();
                }
                None => known.phones.push(KnownPhone {
                    id,
                    name,
                    paired_ms: now_ms(),
                    seen_ms: now_ms(),
                }),
            }
        });
        // For a phone that is known, only its name or the time could be missing.
        is_known || saved.is_ok()
    }
}

/// Port 0 stands for any that is free.
async fn bind(key: &SecretKey, port: u16) -> Result<Endpoint, String> {
    let text = |error: &dyn std::fmt::Display| format!("Phones cannot connect: {error}.");
    // Not every computer has IPv6.
    let optional = BindOpts::default().set_is_required(false);
    endpoint(key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind_addr((Ipv4Addr::UNSPECIFIED, port))
        .and_then(|builder| builder.bind_addr_with_opts((Ipv6Addr::UNSPECIFIED, port), optional))
        .map_err(|error| text(&error))?
        .bind()
        .await
        .map_err(|error| text(&error))
}

async fn accept(endpoint: Endpoint, shared: Arc<Shared>, service: Arc<dyn Service>) {
    let strangers = Arc::new(Semaphore::new(MAX_STRANGERS));
    while let Some(incoming) = endpoint.accept().await {
        // Without a free place, it is refused by being dropped.
        let Ok(place) = strangers.clone().try_acquire_owned() else {
            incoming.refuse();
            continue;
        };
        let (shared, service, endpoint) = (shared.clone(), service.clone(), endpoint.clone());
        tokio::spawn(async move {
            let greeted = timeout(PATIENCE, greet(incoming, &endpoint, &shared)).await;
            drop(place);
            if let Ok(Some(connection)) = greeted {
                attend(connection, &shared, &service).await;
            }
        });
    }
}

/// Finds out who connects. Returns the connection of a phone that may go on.
async fn greet(incoming: Incoming, endpoint: &Endpoint, shared: &Shared) -> Option<Connection> {
    let connection = incoming.await.ok()?;
    let id = connection.remote_id();
    let (mut send, mut receive) = connection.accept_bi().await.ok()?;
    let greeting = receive.read_to_end(MAX_GREETING).await.ok()?;
    let greeting: Greeting = serde_json::from_slice(&greeting).ok()?;
    let is_welcome = shared.check(id, &greeting);
    let reply = match (is_welcome, greeting.code) {
        (true, _) => Reply::Welcome {
            computer: shared.computer.clone(),
            at: link::addresses(&endpoint.addr()),
        },
        (false, Some(_)) => Reply::Expired,
        (false, None) => Reply::Unknown,
    };
    let reply = serde_json::to_vec(&reply).ok()?;
    send.write_all(&reply).await.ok()?;
    send.finish().ok()?;
    if !is_welcome {
        // The phone leaves once it has read the answer.
        connection.closed().await;
        return None;
    }
    Some(connection)
}

/// Answers a phone until it leaves.
async fn attend(connection: Connection, shared: &Shared, service: &Arc<dyn Service>) {
    let id = connection.remote_id();
    {
        // It can have been removed since it was greeted.
        let known = shared.known.lock().unwrap();
        if !known.enabled || !known.phones.iter().any(|phone| phone.id == id) {
            return connection.close(0u32.into(), b"removed");
        }
        let old = shared
            .connected
            .lock()
            .unwrap()
            .insert(id, connection.clone());
        // The phone lost it, or it would not connect again.
        if let Some(old) = old {
            old.close(0u32.into(), b"replaced");
        }
    }
    if let Ok(Ok((send, receive))) = timeout(PATIENCE, connection.accept_bi()).await {
        let stream = Box::new(tokio::io::join(receive, send));
        // Whether the phone asks to end the process does not matter here.
        pony_daemon::talk(stream, service).await;
    }
    connection.close(0u32.into(), b"done");
    let mut connected = shared.connected.lock().unwrap();
    let is_own = |other: &Connection| other.stable_id() == connection.stable_id();
    if connected.get(&id).is_some_and(is_own) {
        connected.remove(&id);
        drop(connected);
        let _ = shared.change(|known| {
            for phone in known.phones.iter_mut().filter(|phone| phone.id == id) {
                phone.seen_ms = now_ms();
            }
        });
    }
}

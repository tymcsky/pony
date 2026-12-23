use std::{
    collections::HashMap,
    io,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};

use async_trait::async_trait;
use pony_protocol::{
    EventEnvelope,
    daemon::{Missed, Notification, PROTOCOL, Request, SessionInfo, Welcome},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    sync::{
        Notify, broadcast,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    task::JoinHandle,
};

use crate::{Listener, socket::Stream};

/// Images are the largest thing that a client sends.
const MAX_LINE_BYTES: u64 = 64 * 1024 * 1024;
const IDLE_CHECK: Duration = Duration::from_secs(5);
/// How often in a row a client can fail to connect, such as while too many files are open, before
/// the process ends. That would stop the work of all sessions.
const ACCEPT_TRIES: u32 = 50;
const ACCEPT_PAUSE: Duration = Duration::from_millis(200);

/// What the background process does. The errors are messages for the user.
#[async_trait]
pub trait Service: Send + Sync + 'static {
    /// Who answers. This is also asked before a client stops an old process.
    async fn welcome(&self) -> Welcome;

    /// Handles all requests but the ones about the connection itself.
    async fn call(&self, request: Request) -> Result<Value, String>;

    /// Returns the events after `after`, and a channel with all later ones.
    async fn subscribe(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<(Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>), String>;

    /// The changes of all sessions.
    fn changes(&self) -> broadcast::Receiver<SessionInfo>;

    /// Whether the process has to stay, although no client is connected and nothing works.
    fn stays(&self) -> bool {
        false
    }

    /// Told again and again whether a client is connected or something works. It must not wait.
    fn in_use(&self, _used: bool) {}

    /// Stops all work, and returns once everything is saved.
    async fn close(&self);
}

/// Answers clients until one of them ends the process, or until nobody has needed it for `idle`.
pub async fn serve(
    mut listener: Listener,
    service: Arc<dyn Service>,
    idle: Duration,
) -> io::Result<()> {
    let clients = Arc::new(AtomicUsize::new(0));
    let shutdown = Arc::new(Notify::new());
    let mut check = tokio::time::interval(IDLE_CHECK.min(idle));
    let mut last_used = Instant::now();
    let mut failures = 0;
    let result = loop {
        tokio::select! {
            stream = listener.accept() => {
                let stream = match stream {
                    Ok(stream) => stream,
                    Err(error) if failures >= ACCEPT_TRIES => break Err(error),
                    Err(_) => {
                        failures += 1;
                        tokio::time::sleep(ACCEPT_PAUSE).await;
                        continue;
                    }
                };
                failures = 0;
                last_used = Instant::now();
                clients.fetch_add(1, Ordering::Relaxed);
                let (service, clients) = (service.clone(), clients.clone());
                let shutdown = shutdown.clone();
                tokio::spawn(async move {
                    if talk(stream, &service).await {
                        shutdown.notify_one();
                    }
                    clients.fetch_sub(1, Ordering::Relaxed);
                });
            }
            () = shutdown.notified() => break Ok(()),
            _ = check.tick() => {
                let used = clients.load(Ordering::Relaxed) > 0 || service.welcome().await.busy;
                service.in_use(used);
                if used || service.stays() {
                    last_used = Instant::now();
                } else if last_used.elapsed() >= idle {
                    break Ok(());
                }
            }
        }
    };
    service.close().await;
    // The address goes away first, so that a new process can start from here on.
    drop(listener);
    result
}

/// Talks with one client until it leaves. Returns whether it wants to end the process.
pub async fn talk(stream: Stream, service: &Arc<dyn Service>) -> bool {
    let (reader, mut writer) = tokio::io::split(stream);
    let (sender, mut lines) = unbounded_channel::<String>();
    let write = tokio::spawn(async move {
        while let Some(line) = lines.recv().await {
            if writer.write_all(line.as_bytes()).await.is_err() || writer.flush().await.is_err() {
                break;
            }
        }
        let _ = writer.shutdown().await;
    });
    let mut client = Connected {
        service,
        sender,
        subscriptions: HashMap::new(),
        changes: None,
    };
    let ends = client.read(BufReader::new(reader)).await;
    client.leave();
    drop(client);
    // The last answer still has to arrive.
    let _ = tokio::time::timeout(Duration::from_secs(5), write).await;
    ends
}

struct Connected<'a> {
    service: &'a Arc<dyn Service>,
    sender: UnboundedSender<String>,
    subscriptions: HashMap<String, JoinHandle<()>>,
    /// Set once the client has said hello.
    changes: Option<JoinHandle<()>>,
}

fn line(value: &Value) -> String {
    format!("{value}\n")
}

fn notification(notification: &Notification) -> String {
    let mut value = json!(notification);
    value["jsonrpc"] = "2.0".into();
    line(&value)
}

fn answer(id: &Value, result: Result<Value, String>) -> String {
    line(&match result {
        Ok(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
        Err(message) => json!({
            "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": message },
        }),
    })
}

impl Connected<'_> {
    async fn read(&mut self, mut reader: impl AsyncBufReadExt + Unpin) -> bool {
        use tokio::io::AsyncReadExt;
        loop {
            let mut text = String::new();
            let read = (&mut reader)
                .take(MAX_LINE_BYTES)
                .read_line(&mut text)
                .await;
            if read.is_err() || !text.ends_with('\n') {
                return false;
            }
            let Ok(message) = serde_json::from_str::<Value>(&text) else {
                return false;
            };
            let id = message["id"].clone();
            let request = match serde_json::from_value::<Request>(message) {
                Ok(request) => request,
                Err(error) => {
                    self.answer(&id, Err(format!("Pony does not understand this: {error}")));
                    continue;
                }
            };
            if let Request::Hello { protocol, .. } = request {
                let result = self.hello(protocol).await;
                self.answer(&id, result);
                continue;
            }
            // An old process has to end for a client that cannot say hello to it.
            if let Request::Shutdown {} = request {
                self.answer(&id, Ok(Value::Null));
                return true;
            }
            if self.changes.is_none() {
                self.answer(&id, Err("Say hello first.".into()));
                continue;
            }
            match request {
                Request::Subscribe { session_id, after } => {
                    self.subscribe(&id, session_id, after).await;
                }
                Request::Unsubscribe { session_id } => {
                    if let Some(task) = self.subscriptions.remove(&session_id) {
                        task.abort();
                    }
                    self.answer(&id, Ok(Value::Null));
                }
                // Commands have to arrive in the order in which they were sent.
                Request::Send { .. } => {
                    let result = self.service.call(request).await;
                    self.answer(&id, result);
                }
                // Loading a session can take a while, and must not hold up the others.
                request => {
                    let (service, sender) = (self.service.clone(), self.sender.clone());
                    tokio::spawn(async move {
                        let result = service.call(request).await;
                        let _ = sender.send(answer(&id, result));
                    });
                }
            }
        }
    }

    fn answer(&self, id: &Value, result: Result<Value, String>) {
        let _ = self.sender.send(answer(id, result));
    }

    async fn hello(&mut self, protocol: u32) -> Result<Value, String> {
        let welcome = self.service.welcome().await;
        if protocol != PROTOCOL {
            return Err(format!(
                "The background process speaks version {PROTOCOL} of the protocol, and this \
                 program version {protocol}. Stop it with `pony daemon stop`, and update both."
            ));
        }
        if self.changes.is_none() {
            let (mut changes, sender) = (self.service.changes(), self.sender.clone());
            self.changes = Some(tokio::spawn(async move {
                loop {
                    let info = match changes.recv().await {
                        Ok(info) => info,
                        // A later state of the same sessions follows.
                        Err(broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(broadcast::error::RecvError::Closed) => return,
                    };
                    let text = notification(&Notification::SessionChanged(info.into()));
                    if sender.send(text).is_err() {
                        return;
                    }
                }
            }));
        }
        Ok(json!(welcome))
    }

    async fn subscribe(&mut self, id: &Value, session_id: String, after: u64) {
        let (events, mut later) = match self.service.subscribe(&session_id, after).await {
            Ok(subscription) => subscription,
            Err(message) => return self.answer(id, Err(message)),
        };
        // The new subscription takes the place of an older one.
        if let Some(task) = self.subscriptions.remove(&session_id) {
            task.abort();
        }
        self.answer(id, Ok(json!(Missed { events })));
        let sender = self.sender.clone();
        let task = tokio::spawn(async move {
            while let Some(event) = later.recv().await {
                if sender
                    .send(notification(&Notification::Event(event.into())))
                    .is_err()
                {
                    return;
                }
            }
        });
        self.subscriptions.insert(session_id, task);
    }

    fn leave(&mut self) {
        let subscriptions = self.subscriptions.drain().map(|(_, task)| task);
        for task in subscriptions.chain(self.changes.take()) {
            task.abort();
        }
    }
}

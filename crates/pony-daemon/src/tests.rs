use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use pony_protocol::{
    Event, EventEnvelope,
    daemon::{Notification, PROTOCOL, Request, SessionInfo, Welcome},
};
use serde_json::{Value, json};
use tokio::{
    sync::{
        broadcast,
        mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    },
    task::JoinHandle,
    time::timeout,
};

use crate::{Client, ConnectError, Incoming, Listener, Service, serve};

const LONG: Duration = Duration::from_secs(60);

/// Has one session, `s`, with one event.
struct Fake {
    busy: bool,
    later: Mutex<Vec<UnboundedSender<EventEnvelope>>>,
    changes: broadcast::Sender<SessionInfo>,
    requests: Mutex<Vec<Request>>,
}

fn event(seq: u64) -> EventEnvelope {
    EventEnvelope {
        thread_id: "s".into(),
        seq,
        at_ms: 0,
        event: Event::ThreadRenamed { name: "n".into() },
    }
}

#[async_trait]
impl Service for Fake {
    async fn welcome(&self) -> Welcome {
        Welcome {
            protocol: PROTOCOL,
            version: "1".into(),
            program: "pony".into(),
            build: String::new(),
            pid: 1,
            busy: self.busy,
        }
    }

    async fn call(&self, request: Request) -> Result<Value, String> {
        let answer = match &request {
            Request::Open { .. } => Err("It is gone.".into()),
            Request::List { .. } => Ok(json!([])),
            _ => Ok(Value::Null),
        };
        self.requests.lock().unwrap().push(request);
        answer
    }

    async fn subscribe(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<(Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>), String> {
        if session_id != "s" {
            return Err("There is no such session.".into());
        }
        let (sender, receiver) = unbounded_channel();
        self.later.lock().unwrap().push(sender);
        let missed = [event(1)].into_iter().filter(|event| event.seq > after);
        Ok((missed.collect(), receiver))
    }

    fn changes(&self) -> broadcast::Receiver<SessionInfo> {
        self.changes.subscribe()
    }

    async fn close(&self) {}
}

fn run(home: &Path, busy: bool, idle: Duration) -> (Arc<Fake>, JoinHandle<std::io::Result<()>>) {
    let fake = Arc::new(Fake {
        busy,
        later: Mutex::default(),
        changes: broadcast::channel(8).0,
        requests: Mutex::default(),
    });
    let listener = Listener::open(home).unwrap().unwrap();
    let task = tokio::spawn(serve(listener, fake.clone(), idle));
    (fake, task)
}

async fn next(incoming: &mut UnboundedReceiver<Incoming>) -> Incoming {
    let next = timeout(LONG, incoming.recv()).await;
    next.expect("nothing arrived").unwrap()
}

#[tokio::test]
async fn requests_are_answered() {
    let home = tempfile::tempdir().unwrap();
    let (fake, _task) = run(home.path(), false, LONG);
    let (client, welcome, _incoming) = Client::connect_running(home.path(), "test").await.unwrap();
    assert_eq!(welcome.version, "1");
    assert!(client.list(None).await.unwrap().is_empty());
    assert_eq!(client.open("s").await.unwrap_err(), "It is gone.");
    client.close("s").await.unwrap();
    assert_eq!(fake.requests.lock().unwrap().len(), 3);
}

#[tokio::test]
async fn a_client_catches_up_and_then_gets_what_happens() {
    let home = tempfile::tempdir().unwrap();
    let (fake, _task) = run(home.path(), false, LONG);
    let connection = Client::connect_running(home.path(), "test").await;
    let (client, _, mut incoming) = connection.unwrap();
    assert!(client.subscribe("other", 0).await.is_err());
    assert_eq!(client.subscribe("s", 0).await.unwrap().events.len(), 1);
    assert!(client.subscribe("s", 1).await.unwrap().events.is_empty());
    for sender in fake.later.lock().unwrap().iter() {
        // The first subscription was replaced, so this only counts once.
        let _ = sender.send(event(2));
    }
    let Incoming::Notification(notification) = next(&mut incoming).await else {
        panic!("the connection was lost");
    };
    assert!(matches!(*notification, Notification::Event(event) if event.seq == 2));
    client
        .call::<()>(&Request::Unsubscribe {
            session_id: "s".into(),
        })
        .await
        .unwrap();
    assert!(incoming.try_recv().is_err());
}

#[tokio::test]
async fn a_stopped_process_tells_its_clients_and_can_be_followed_by_another() {
    let home = tempfile::tempdir().unwrap();
    let (_, task) = run(home.path(), true, LONG);
    assert!(Listener::open(home.path()).unwrap().is_none());
    let connection = Client::connect_running(home.path(), "test").await;
    let (client, _, _incoming) = connection.unwrap();
    assert!(Client::stop(home.path()).await.unwrap());
    task.await.unwrap().unwrap();
    // In a real process the end of the program closes the connections.
    drop(client);
    assert!(!Client::stop(home.path()).await.unwrap());
    let missing = Client::connect_running(home.path(), "test").await;
    assert!(matches!(missing, Err(ConnectError::NotRunning)));
    let _next = run(home.path(), false, LONG);
    Client::connect_running(home.path(), "test").await.unwrap();
}

#[tokio::test]
async fn the_process_ends_when_nobody_needs_it() {
    let home = tempfile::tempdir().unwrap();
    let idle = Duration::from_millis(50);
    let (_, task) = run(home.path(), false, idle);
    timeout(LONG, task).await.unwrap().unwrap().unwrap();
    // One that works stays.
    let (_, mut task) = run(home.path(), true, idle);
    assert!(timeout(idle * 6, &mut task).await.is_err());
}

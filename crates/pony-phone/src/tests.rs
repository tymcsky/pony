use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use pony_daemon::Service;
use pony_protocol::{
    EventEnvelope,
    daemon::{PROTOCOL, Request, SessionInfo, SessionState, Welcome},
};
use serde_json::{Value, json};
use tokio::sync::{
    broadcast,
    mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
};

use crate::{Host, KeyStore, Notice, NoticeKind, Phone, Shell, State, watch::session};

const LONG: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Keys(Mutex<Option<String>>);

impl KeyStore for Keys {
    fn load(&self) -> Result<Option<String>, String> {
        Ok(self.0.lock().unwrap().clone())
    }

    fn save(&self, key: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(key.into());
        Ok(())
    }
}

/// Has one session, `s`.
struct Fake {
    state: Mutex<SessionState>,
    changes: broadcast::Sender<SessionInfo>,
}

impl Fake {
    fn set(&self, state: SessionState) {
        *self.state.lock().unwrap() = state;
        let _ = self.changes.send(session("s", state));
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
            busy: false,
        }
    }

    async fn call(&self, request: Request) -> Result<Value, String> {
        match request {
            Request::List { .. } => Ok(json!([session("s", *self.state.lock().unwrap())])),
            _ => Err("No.".into()),
        }
    }

    async fn subscribe(
        &self,
        _: &str,
        _: u64,
    ) -> Result<(Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>), String> {
        Err("No.".into())
    }

    fn changes(&self) -> broadcast::Receiver<SessionInfo> {
        self.changes.subscribe()
    }

    async fn close(&self) {}
}

#[derive(Debug)]
enum Told {
    Message(Value),
    Notice(Notice),
    State(State),
}

struct Screen(UnboundedSender<Told>);

impl Shell for Screen {
    fn message(&self, text: String) {
        let _ = self
            .0
            .send(Told::Message(serde_json::from_str(&text).unwrap()));
    }

    fn notice(&self, notice: Notice) {
        let _ = self.0.send(Told::Notice(notice));
    }

    fn changed(&self, state: State) {
        let _ = self.0.send(Told::State(state));
    }
}

struct Computer {
    host: Host,
    service: Arc<Fake>,
}

async fn computer(home: &Path) -> Computer {
    let service = Arc::new(Fake {
        state: Mutex::default(),
        changes: broadcast::channel(8).0,
    });
    let host = Host::new(home, "DESK".into(), Box::new(Keys::default()));
    host.enable(true, service.clone()).await.unwrap();
    assert_eq!(host.status().await.problem, None);
    Computer { host, service }
}

fn phone(folder: &Path) -> (Arc<Phone>, UnboundedReceiver<Told>) {
    let (sender, told) = unbounded_channel();
    let file = folder.join("phone.json");
    let phone = Phone::new(file, "Pixel".into(), Arc::new(Screen(sender))).unwrap();
    tokio::spawn(phone.clone().run());
    (phone, told)
}

/// Waits for something that the phone is told, and skips the rest.
async fn wait<T>(told: &mut UnboundedReceiver<Told>, find: impl Fn(&Told) -> Option<T>) -> T {
    let search = async {
        loop {
            if let Some(found) = find(&told.recv().await.unwrap()) {
                return found;
            }
        }
    };
    let found = tokio::time::timeout(LONG, search).await;
    found.expect("the phone was not told")
}

fn is_connected(connected: bool) -> impl Fn(&Told) -> Option<()> {
    move |told| match told {
        Told::State(state) => (state.connected == connected).then_some(()),
        _ => None,
    }
}

fn is_notice(kind: NoticeKind) -> impl Fn(&Told) -> Option<()> {
    move |told| match told {
        Told::Notice(notice) => (notice.kind == kind).then_some(()),
        _ => None,
    }
}

#[tokio::test]
async fn a_paired_phone_can_ask_and_hears_what_happens() {
    let folder = tempfile::tempdir().unwrap();
    let desk = computer(folder.path()).await;
    let (phone, mut told) = phone(folder.path());
    phone.set_visible(true);
    let link = desk.host.pair().await.unwrap();
    assert!(link.code.len() > 20 && link.code.iter().all(|row| row.len() == link.code.len()));
    phone.pair(&link.link).await.unwrap();
    assert_eq!(phone.state().computer.as_deref(), Some("DESK"));
    wait(&mut told, is_connected(true)).await;
    phone.send(&json!({ "id": 7, "method": "sessions/list", "params": {} }).to_string());
    let answer = wait(&mut told, |told| match told {
        Told::Message(message) if message["id"] == 7 => Some(message.clone()),
        _ => None,
    });
    assert_eq!(answer.await["result"][0]["session_id"], "s");
    desk.service.set(SessionState::Working);
    desk.service.set(SessionState::NeedsYou);
    wait(&mut told, is_notice(NoticeKind::NeedsYou)).await;
    let phones = desk.host.status().await.phones;
    assert_eq!(
        (phones[0].name.as_str(), phones[0].connected),
        ("Pixel", true)
    );
}

#[tokio::test]
async fn a_link_works_once_and_strangers_are_refused() {
    let folder = tempfile::tempdir().unwrap();
    let desk = computer(folder.path()).await;
    let link = desk.host.pair().await.unwrap().link;
    let (first, _told) = phone(&folder.path().join("first"));
    first.pair(&link).await.unwrap();
    let (second, _told) = phone(&folder.path().join("second"));
    let error = second.pair(&link).await.unwrap_err();
    assert!(error.contains("used already"), "{error}");
    assert_eq!(second.state().computer, None);
    let guess = link.replace(link.split(['/', '?']).nth(4).unwrap(), &"0".repeat(32));
    assert!(second.pair(&guess).await.is_err());
    assert_eq!(desk.host.status().await.phones.len(), 1);
}

#[tokio::test]
async fn a_removed_phone_is_out_at_once_and_knows_it() {
    let folder = tempfile::tempdir().unwrap();
    let desk = computer(folder.path()).await;
    let (phone, mut told) = phone(folder.path());
    phone.set_visible(true);
    phone
        .pair(&desk.host.pair().await.unwrap().link)
        .await
        .unwrap();
    wait(&mut told, is_connected(true)).await;
    let id = desk.host.status().await.phones[0].id.clone();
    desk.host.remove(&id).await.unwrap();
    wait(&mut told, |told| match told {
        Told::State(state) => state.computer.is_none().then_some(()),
        _ => None,
    })
    .await;
    assert!(desk.host.status().await.phones.is_empty());
    phone.send(&json!({ "id": 1, "method": "sessions/list", "params": {} }).to_string());
    wait(&mut told, |told| match told {
        Told::Message(message) => message["error"].is_object().then_some(()),
        _ => None,
    })
    .await;
}

#[tokio::test]
async fn in_the_background_it_only_stays_while_something_works() {
    let folder = tempfile::tempdir().unwrap();
    let desk = computer(folder.path()).await;
    let (phone, mut told) = phone(folder.path());
    phone.set_visible(true);
    phone
        .pair(&desk.host.pair().await.unwrap().link)
        .await
        .unwrap();
    wait(&mut told, is_connected(true)).await;
    desk.service.set(SessionState::Working);
    wait(&mut told, is_notice(NoticeKind::Settled)).await;
    phone.set_visible(false);
    assert!(phone.state().follows);
    desk.service.set(SessionState::Idle);
    wait(&mut told, is_notice(NoticeKind::Done)).await;
    wait(&mut told, is_connected(false)).await;
    // A short visit finds out what happened since.
    desk.service.set(SessionState::NeedsYou);
    assert!(phone.check(LONG).await);
    wait(&mut told, is_notice(NoticeKind::NeedsYou)).await;
}

#[tokio::test]
async fn nobody_gets_in_while_access_is_off() {
    let folder = tempfile::tempdir().unwrap();
    let desk = computer(folder.path()).await;
    let (phone, mut told) = phone(folder.path());
    phone.set_visible(true);
    phone
        .pair(&desk.host.pair().await.unwrap().link)
        .await
        .unwrap();
    wait(&mut told, is_connected(true)).await;
    desk.host.enable(false, desk.service.clone()).await.unwrap();
    wait(&mut told, is_connected(false)).await;
    assert!(desk.host.pair().await.is_err());
    // The phone is still known when access is on again.
    desk.host.enable(true, desk.service.clone()).await.unwrap();
    assert_eq!(desk.host.status().await.phones.len(), 1);
}

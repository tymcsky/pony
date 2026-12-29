//! Pony on a phone: what a phone may do, and how one is paired.

use std::{
    collections::HashSet,
    env,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use clap::Subcommand;
use pony_daemon::{Client, Program, Service};
use pony_engine::Projects;
use pony_phone::{Host, KeyStore};
use pony_protocol::{
    EventEnvelope,
    daemon::{PhoneLink, PhoneStatus, Request, SessionInfo, Welcome},
};
use pony_workspace::{Scope, Workspace};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc::UnboundedReceiver};

use crate::{auth, daemon::Daemon, text};

/// How many files a search returns.
const MAX_FOUND: usize = 60;

#[derive(Subcommand)]
pub enum Action {
    /// Show whether phones can connect, and which ones are paired
    Status,
    /// Let paired phones use Pony on this computer, also from other networks
    On,
    /// Let no phone in. They stay paired
    Off,
    /// Show a code that pairs one phone, for 5 minutes
    Pair,
    /// Forget a phone
    Remove {
        /// Its name, or the start of its identifier
        phone: String,
    },
}

pub async fn run(home: &Path, action: &Action) -> anyhow::Result<()> {
    let program = Program::new(env::current_exe()?);
    let (client, ..) = Client::connect(home, &program, "phone settings").await?;
    let call = async |request: Request| -> anyhow::Result<PhoneStatus> {
        client.call(&request).await.map_err(anyhow::Error::msg)
    };
    match action {
        Action::Status => print_status(&call(Request::Phones {}).await?),
        Action::On => print_status(&call(Request::EnablePhones { enabled: true }).await?),
        Action::Off => print_status(&call(Request::EnablePhones { enabled: false }).await?),
        Action::Pair => {
            if !call(Request::Phones {}).await?.enabled {
                call(Request::EnablePhones { enabled: true }).await?;
                println!("Paired phones can now use Pony on this computer.");
            }
            let link: Result<PhoneLink, String> = client.call(&Request::PairPhone {}).await;
            let link = link.map_err(anyhow::Error::msg)?;
            io::stdout().write_all(picture(&link.code).as_bytes())?;
            println!(
                "Scan this in Pony on your phone, or paste this there:\n\n{}\n",
                link.link
            );
            println!("It pairs one phone, in the next 5 minutes. Show it to nobody.");
        }
        Action::Remove { phone } => {
            let status = call(Request::Phones {}).await?;
            let found = status.phones.iter().filter(|known| {
                known.name.eq_ignore_ascii_case(phone) || known.id.starts_with(phone.as_str())
            });
            let found: Vec<_> = found.collect();
            let [found] = found[..] else {
                anyhow::bail!(
                    "{} phones match {phone}. `pony phone` lists them",
                    found.len()
                );
            };
            let id = found.id.clone();
            print_status(&call(Request::RemovePhone { id }).await?);
        }
    }
    Ok(())
}

fn print_status(status: &PhoneStatus) {
    println!(
        "{}",
        match (&status.problem, status.enabled, status.reachable) {
            (Some(problem), ..) => problem,
            (_, false, _) => "Phones cannot connect. `pony phone pair` changes that.",
            (_, _, true) => "Paired phones can connect, also from other networks.",
            (_, _, false) =>
                "Paired phones can connect. No relay is reached yet, so this may only work in the same network.",
        }
    );
    for phone in &status.phones {
        let state = if phone.connected {
            "connected"
        } else {
            "not connected"
        };
        let id = &phone.id[..phone.id.len().min(8)];
        println!("  {}  {id}  {state}", text::printable(&phone.name));
    }
}

/// The code in characters, with two rows in each line. Scanners need the light border.
fn picture(code: &[String]) -> String {
    const BORDER: usize = 2;
    let size = code.len() + 2 * BORDER;
    let is_dark = |row: usize, column: usize| {
        let inside = |at: usize| at.checked_sub(BORDER);
        let line = inside(row).and_then(|row| code.get(row));
        let square = line.zip(inside(column));
        square.is_some_and(|(line, column)| line.as_bytes().get(column) == Some(&b'1'))
    };
    let mut text = String::new();
    for row in (0..size).step_by(2) {
        // White on black, whatever colors the terminal has.
        text += "\x1b[97;40m";
        for column in 0..size {
            text.push(match (is_dark(row, column), is_dark(row + 1, column)) {
                (false, false) => '█',
                (false, true) => '▀',
                (true, false) => '▄',
                (true, true) => ' ',
            });
        }
        text += "\x1b[0m\n";
    }
    text
}

/// The key that phones know this computer by.
struct Keys {
    service: String,
    file: PathBuf,
}

impl KeyStore for Keys {
    fn load(&self) -> Result<Option<String>, String> {
        if let Ok(key) = std::fs::read_to_string(&self.file) {
            return Ok(Some(key));
        }
        match auth::entry(&self.service).and_then(|entry| entry.get_password()) {
            Ok(key) => Ok(Some(key)),
            Err(keyring::Error::NoEntry) => Ok(None),
            // Without a store, there is a file from the first time on.
            Err(_) if cfg!(unix) => Ok(None),
            Err(error) => Err(format!("Cannot read the credential store: {error}.")),
        }
    }

    fn save(&self, key: &str) -> Result<(), String> {
        let saved = auth::entry(&self.service).and_then(|entry| entry.set_password(key));
        match saved {
            Ok(()) => Ok(()),
            #[cfg(unix)]
            Err(_) => {
                use std::os::unix::fs::OpenOptionsExt;
                let mut options = std::fs::OpenOptions::new();
                let options = options.create_new(true).write(true).mode(0o600);
                let file = options.open(&self.file);
                file.and_then(|mut file| file.write_all(key.as_bytes()))
                    .map_err(|error| format!("Cannot save the key for phones: {error}."))
            }
            #[cfg(not(unix))]
            Err(error) => Err(format!("Cannot use the credential store: {error}.")),
        }
    }
}

pub fn host(home: &Path) -> Host {
    let variables = ["COMPUTERNAME", "HOSTNAME"];
    let name = variables.iter().find_map(|name| env::var(name).ok());
    let name = name.or_else(|| {
        let file = std::fs::read_to_string("/etc/hostname").ok();
        file.map(|name| name.trim().to_owned())
    });
    let name = name.filter(|name| !name.is_empty());
    let keys = Keys {
        // Another folder is another Pony, and two cannot share a key.
        service: format!("phones {}", home.display()),
        file: home.join("phones.key"),
    };
    let name = name.unwrap_or_else(|| "Your computer".into());
    Host::new(home, name, Box::new(keys))
}

/// Answers what a client elsewhere wants to see of a project.
pub fn look(request: Request) -> Result<Value, String> {
    Ok(match request {
        Request::Changes { cwd, scope } => {
            let scope: Scope = serde_json::from_value(json!(scope)).map_err(|e| e.to_string())?;
            json!(Workspace::open(&cwd)?.changes(scope)?)
        }
        Request::ListFolder { cwd, path } => json!(Workspace::open(&cwd)?.list(&path)?),
        Request::ReadFile { cwd, path } => json!(Workspace::open(&cwd)?.read(&path)?),
        Request::FindFiles { cwd, query } => {
            json!(Workspace::open(&cwd)?.find(&query, MAX_FOUND))
        }
        _ => return Err("This is not about the files of a project.".into()),
    })
}

/// What a phone can use. It works with sessions in the projects that already have one, and changes
/// neither the settings, nor which projects are trusted, nor which phones are paired. So a phone
/// that gets lost is one that can be removed.
pub struct ForPhones(Arc<Daemon>);

impl ForPhones {
    pub fn of(daemon: &Arc<Daemon>) -> Arc<dyn Service> {
        Arc::new(ForPhones(daemon.clone()))
    }

    fn check(&self, request: &Request) -> Result<(), String> {
        let folder = match request {
            Request::List { .. }
            | Request::Projects {}
            | Request::Open { .. }
            | Request::Send { .. }
            | Request::Output { .. }
            | Request::Context { .. }
            | Request::Branch { .. }
            | Request::Archive { .. }
            | Request::LookAtPull { .. }
            | Request::FollowPull { .. }
            | Request::LocalStatus {}
            | Request::LocalStart { .. }
            | Request::LocalStop { .. } => return Ok(()),
            Request::Start { cwd, .. }
            | Request::Project { cwd }
            | Request::Changes { cwd, .. }
            | Request::ListFolder { cwd, .. }
            | Request::ReadFile { cwd, .. }
            | Request::FindFiles { cwd, .. } => cwd,
            _ => return Err("This can only be done on your computer.".into()),
        };
        let projects = Projects::new(self.0.home()).list();
        let sessions = self.0.list(None)?;
        let known = sessions.iter().flat_map(|session| {
            let copy = session.copy.as_deref();
            copy.into_iter().chain([session.cwd.as_path()])
        });
        let own = projects
            .iter()
            .flat_map(|project| [project.text.cwd.as_path(), project.folder.as_path()]);
        let known: HashSet<&Path> = known.chain(own).collect();
        match known.contains(folder.as_path()) {
            true => Ok(()),
            false => Err("Start a session in this folder on your computer first.".into()),
        }
    }
}

#[async_trait]
impl Service for ForPhones {
    async fn welcome(&self) -> Welcome {
        self.0.welcome().await
    }

    async fn call(&self, request: Request) -> Result<Value, String> {
        self.check(&request)?;
        self.0.call(request).await
    }

    async fn subscribe(
        &self,
        session_id: &str,
        after: u64,
    ) -> Result<(Vec<EventEnvelope>, UnboundedReceiver<EventEnvelope>), String> {
        self.0.subscribe(session_id, after).await
    }

    fn changes(&self) -> broadcast::Receiver<SessionInfo> {
        self.0.changes()
    }

    async fn close(&self) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_code_has_a_light_border() {
        let picture = picture(&["11".into(), "01".into()]);
        let lines: Vec<_> = picture.lines().collect();
        assert_eq!(lines.len(), 3);
        assert!(lines[0].contains("██████"));
        assert!(lines[1].contains("██▄ ██"));
    }

    #[tokio::test]
    async fn a_phone_cannot_change_what_it_may_do() {
        let home = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let daemon = Arc::new(Daemon::new(home.path().into()).unwrap());
        let phone = ForPhones::of(&daemon);
        let cwd = PathBuf::from(project.path());
        for request in [
            Request::Phones {},
            Request::PairPhone {},
            Request::EnablePhones { enabled: true },
            Request::ReadSettings {},
            Request::Keys {},
            Request::RunTask { id: "a".into() },
            Request::DeleteProject { id: "a".into() },
            Request::Trust {
                cwd: cwd.clone(),
                trusted: true,
            },
            Request::Shutdown {},
        ] {
            let error = phone.call(request).await.unwrap_err();
            assert_eq!(error, "This can only be done on your computer.");
        }
        let read = Request::ReadFile {
            cwd,
            path: "a".into(),
        };
        assert!(
            phone
                .call(read)
                .await
                .unwrap_err()
                .contains("Start a session")
        );
        let list = phone.call(Request::List { cwd: None }).await.unwrap();
        assert_eq!(list, json!([]));
    }

    #[tokio::test]
    async fn a_phone_starts_and_stops_models_but_does_not_set_them_up() {
        let home = tempfile::tempdir().unwrap();
        let settings = "[models.small]\nbase_url = \"http://127.0.0.1:9\"\n\
                        [models.small.server]\nprogram = \"no-such-program\"\n";
        std::fs::write(home.path().join("config.toml"), settings).unwrap();
        let daemon = Arc::new(Daemon::new(home.path().into()).unwrap());
        let phone = ForPhones::of(&daemon);
        let status = phone.call(Request::LocalStatus {}).await.unwrap();
        assert_eq!(status["models"][0]["name"], "small");
        assert_eq!(status["models"][0]["state"], "stopped");
        let name = || "small".to_string();
        let start = phone.call(Request::LocalStart { name: name() }).await;
        assert!(start.unwrap_err().contains("There is no program"));
        phone
            .call(Request::LocalStop { name: name() })
            .await
            .unwrap();
        for request in [
            Request::ChangeSettings {
                version: String::new(),
                changes: Vec::new(),
            },
            Request::LocalFiles {},
            Request::LocalReadCommand {
                script: None,
                text: "llama-server".into(),
            },
        ] {
            let error = phone.call(request).await.unwrap_err();
            assert_eq!(error, "This can only be done on your computer.");
        }
    }
}

//! The switch that keeps this computer from falling asleep while the desktop app runs, so that phones
//! and scheduled tasks find it. It is off until the user turns it on, and the app remembers that.

mod lock;

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;

use lock::Lock;

/// What the interface shows about it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Status {
    enabled: bool,
    /// Why the computer can still fall asleep, although that is on.
    problem: Option<String>,
}

/// What is kept in the file.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
struct Saved {
    enabled: bool,
}

#[derive(Default)]
struct State {
    enabled: bool,
    lock: Option<Lock>,
    problem: Option<String>,
}

impl State {
    /// Takes the lock or lets go of it, as the user chose.
    async fn apply(&mut self) {
        if !self.enabled {
            self.lock = None;
            self.problem = None;
        } else if self.lock.is_none() {
            let taken = Lock::take().await;
            self.problem = taken
                .as_ref()
                .err()
                .map(|error| format!("Cannot keep this computer awake: {error}."));
            self.lock = taken.ok();
        }
    }

    fn status(&self) -> Status {
        Status {
            enabled: self.enabled,
            problem: self.problem.clone(),
        }
    }
}

/// Keeps the computer awake while the user wants that.
pub struct Awake {
    file: PathBuf,
    state: Mutex<State>,
}

impl Awake {
    pub fn new(home: &Path) -> Self {
        let file = home.join("awake.json");
        let (enabled, problem) = match read(&file) {
            Ok(saved) => (saved.enabled, None),
            Err(error) => (
                false,
                Some(format!("Cannot read {}: {error}.", file.display())),
            ),
        };
        Awake {
            file,
            state: Mutex::new(State {
                enabled,
                lock: None,
                problem,
            }),
        }
    }

    /// Goes on with what the user chose last time.
    pub async fn start(&self) {
        let mut state = self.state.lock().await;
        if state.enabled {
            state.apply().await;
        }
    }

    pub async fn enable(&self, enabled: bool) -> Result<Status, String> {
        let mut state = self.state.lock().await;
        write(&self.file, Saved { enabled })
            .map_err(|error| format!("Cannot write {}: {error}.", self.file.display()))?;
        state.enabled = enabled;
        state.apply().await;
        Ok(state.status())
    }

    pub async fn status(&self) -> Status {
        self.state.lock().await.status()
    }
}

fn read(file: &Path) -> io::Result<Saved> {
    match fs::read(file) {
        Ok(text) => Ok(serde_json::from_slice(&text)?),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Saved::default()),
        Err(error) => Err(error),
    }
}

/// Replaces the file in one step, so that a crash leaves either the old or the new one.
fn write(file: &Path, saved: Saved) -> io::Result<()> {
    let new = file.with_extension("new");
    fs::write(&new, serde_json::to_vec(&saved)?)?;
    fs::rename(new, file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn it_is_off_until_turned_on_and_then_remembered() {
        let home = tempfile::tempdir().unwrap();
        let awake = Awake::new(home.path());
        awake.start().await;
        assert!(!awake.status().await.enabled);
        assert!(awake.state.lock().await.lock.is_none());

        let status = awake.enable(true).await.unwrap();
        assert!(status.enabled);
        // Elsewhere it depends on whether the computer runs systemd.
        if cfg!(any(windows, target_os = "macos")) {
            assert_eq!(status.problem, None);
        }
        drop(awake);

        let awake = Awake::new(home.path());
        awake.start().await;
        assert!(awake.status().await.enabled);
        let is_held = awake.state.lock().await.lock.is_some();
        assert_eq!(is_held, awake.status().await.problem.is_none());

        let status = awake.enable(false).await.unwrap();
        assert!(!status.enabled && status.problem.is_none());
        assert!(awake.state.lock().await.lock.is_none());
        assert!(!Awake::new(home.path()).status().await.enabled);
    }

    #[tokio::test]
    async fn a_damaged_file_is_reported() {
        let home = tempfile::tempdir().unwrap();
        fs::write(home.path().join("awake.json"), "{").unwrap();
        let awake = Awake::new(home.path());
        awake.start().await;
        let status = awake.status().await;
        assert!(!status.enabled);
        assert!(status.problem.unwrap().contains("awake.json"));
    }
}

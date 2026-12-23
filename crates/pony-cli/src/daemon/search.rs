//! The user's own search server, which runs while Pony is in use.

use std::{
    path::{Path, PathBuf},
    time::Duration,
};

use pony_local::LocalServers;
use tokio::{sync::Mutex, time::Instant};

use crate::{config, setup};

/// How long a server has before Pony starts it again. One that is broken must not start all the time.
const PAUSE: Duration = Duration::from_secs(60);

#[derive(Default)]
struct State {
    /// When Pony last tried to start it, while it is wanted.
    tried: Option<Instant>,
    /// Pony may have started one, now or before a crash.
    may_run: bool,
    closed: bool,
}

pub struct SearchServer {
    home: PathBuf,
    servers: LocalServers,
    state: Mutex<State>,
}

impl SearchServer {
    pub fn new(home: &Path) -> Self {
        SearchServer {
            home: home.to_owned(),
            servers: LocalServers::new(home.join("search")),
            state: Mutex::new(State {
                may_run: true,
                ..State::default()
            }),
        }
    }

    /// Starts the server while Pony is in use, and stops it after that. One that the user started
    /// is used as it is, and goes on.
    pub async fn keep(&self, used: bool) {
        // The last call may still wait for the server.
        let Ok(mut state) = self.state.try_lock() else {
            return;
        };
        if state.closed {
            return;
        }
        // A file with a mistake says nothing about what the user wants.
        let Ok(settings) = config::of_user(&self.home) else {
            return;
        };
        let wanted = settings.search.startable().filter(|_| used);
        let Some(server) = wanted else {
            return self.stop(&mut state).await;
        };
        let waits = state.tried.is_some_and(|tried| tried.elapsed() < PAUSE);
        if waits || self.servers.is_ready(&server.url).await {
            return;
        }
        state.tried = Some(Instant::now());
        state.may_run = true;
        let hidden = setup::hidden_variables(&settings);
        if let Err(error) = self.servers.start(&server, &hidden).await {
            eprintln!("The search server does not start: {error}");
        }
    }

    async fn stop(&self, state: &mut State) {
        state.tried = None;
        if !state.may_run {
            return;
        }
        match self.servers.stop_started().await {
            Ok(()) => state.may_run = false,
            Err(error) => eprintln!("The search server does not stop: {error}"),
        }
    }

    /// Stops it for good, because Pony ends.
    pub async fn close(&self) {
        let mut state = self.state.lock().await;
        state.closed = true;
        self.stop(&mut state).await;
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, net::TcpListener};

    use super::*;

    fn home(url: &str) -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let program = std::env::current_exe().unwrap();
        // It ends at once, which is enough to see that it was started.
        let text = format!(
            "[search]\nurl = \"{url}\"\n[search.server]\nprogram = {:?}\nargs = [\"--list\"]\n",
            program.to_str().unwrap()
        );
        fs::write(home.path().join("config.toml"), text).unwrap();
        home
    }

    #[tokio::test]
    async fn it_starts_only_while_pony_is_in_use() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", port.local_addr().unwrap());
        drop(port);
        let home = home(&url);
        let log = home.path().join("search/search.log");
        let search = SearchServer::new(home.path());
        search.keep(false).await;
        assert!(!log.exists());
        search.keep(true).await;
        assert!(log.exists());

        // It is not started all the time.
        fs::remove_file(&log).ok();
        let tried = search.state.lock().await.tried;
        search.keep(true).await;
        assert!(tried.is_some() && search.state.lock().await.tried == tried);

        search.close().await;
        assert!(!search.state.lock().await.may_run);
        search.keep(true).await;
        assert!(search.state.lock().await.tried.is_none());
    }

    #[tokio::test]
    async fn a_server_that_runs_already_is_used() {
        let own = TcpListener::bind("127.0.0.1:0").unwrap();
        own.set_nonblocking(true).unwrap();
        let url = format!("http://{}", own.local_addr().unwrap());
        let own = tokio::net::TcpListener::from_std(own).unwrap();
        let task = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            loop {
                let (mut stream, _) = own.accept().await.unwrap();
                let _ = stream.read(&mut [0; 4096]).await;
                let answer =
                    "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
                let _ = stream.write_all(answer.as_bytes()).await;
            }
        });
        let home = home(&url);
        let search = SearchServer::new(home.path());
        search.keep(true).await;
        search.keep(false).await;
        assert!(!home.path().join("search/search.log").exists());
        assert!(!task.is_finished());
    }
}

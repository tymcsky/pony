//! The connection itself: a named pipe on Windows, and a Unix socket elsewhere.
//!
//! Its address has a random part, so no other program can take it first. A file in Pony's own
//! folder, which commands in the sandbox cannot change, names it.

use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io,
    path::Path,
    thread,
    time::Duration,
};

use tokio::io::{AsyncRead, AsyncWrite};

use crate::folder;

const LOCK_TRIES: u32 = 10;
const LOCK_PAUSE: Duration = Duration::from_millis(30);

pub trait Connection: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Connection for T {}

pub type Stream = Box<dyn Connection>;

/// Waits for clients. There is one for each of Pony's folders.
pub struct Listener {
    system: system::Listener,
    address: std::path::PathBuf,
    /// Held as long as the process runs.
    _lock: File,
}

impl Listener {
    /// `None` if another process already listens.
    pub fn open(home: &Path) -> io::Result<Option<Self>> {
        let folder = folder(home);
        fs::create_dir_all(&folder)?;
        let mut options = OpenOptions::new();
        options.create(true).truncate(false).write(true);
        let lock = options.open(folder.join("lock"))?;
        for turn in 1.. {
            match lock.try_lock() {
                Ok(()) => break,
                // The other process may be about to end.
                Err(TryLockError::WouldBlock) if turn < LOCK_TRIES => thread::sleep(LOCK_PAUSE),
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(error)) => return Err(error),
            }
        }
        let (system, name) = system::Listener::open()?;
        let address = folder.join("address");
        let new = folder.join("address.new");
        fs::write(&new, name)?;
        fs::rename(&new, &address)?;
        Ok(Some(Listener {
            system,
            address,
            _lock: lock,
        }))
    }

    pub async fn accept(&mut self) -> io::Result<Stream> {
        self.system.accept().await
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.address);
    }
}

/// Connects to the process that listens for this folder.
pub async fn connect(home: &Path) -> io::Result<Stream> {
    let address = fs::read_to_string(folder(home).join("address"))?;
    system::connect(address.trim()).await
}

#[cfg(unix)]
mod system {
    use std::{
        env, fs, io,
        os::unix::fs::{DirBuilderExt, MetadataExt},
        path::PathBuf,
    };

    use nix::unistd::Uid;
    use tokio::net::{UnixListener, UnixStream};

    use super::Stream;

    pub struct Listener {
        listener: UnixListener,
        path: PathBuf,
    }

    /// A folder that only the user can enter. The sandbox on Linux hides `/run` and `/tmp`, and the
    /// one on macOS knows the name of this folder.
    fn folder() -> io::Result<PathBuf> {
        let run = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let run = run.filter(|run| run.starts_with("/run") && run.is_dir());
        let base = match run {
            Some(run) => run,
            None if cfg!(target_os = "linux") => "/tmp".into(),
            None => env::temp_dir(),
        };
        let user = Uid::effective();
        let folder = base.join(format!("pony-daemon-{user}"));
        match fs::DirBuilder::new().mode(0o700).create(&folder) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        // Somebody else could have made it before.
        let found = fs::symlink_metadata(&folder)?;
        if !found.is_dir() || found.uid() != user.as_raw() || found.mode() & 0o077 != 0 {
            let message = format!("{} belongs to somebody else", folder.display());
            return Err(io::Error::other(message));
        }
        Ok(folder)
    }

    impl Listener {
        pub fn open() -> io::Result<(Self, String)> {
            let id = uuid::Uuid::now_v7().simple().to_string();
            // The path of a socket can only have about 100 characters.
            let path = folder()?.join(&id[id.len() - 12..]);
            let listener = UnixListener::bind(&path)?;
            let name = path.to_string_lossy().into_owned();
            Ok((Listener { listener, path }, name))
        }

        pub async fn accept(&mut self) -> io::Result<Stream> {
            let (stream, _) = self.listener.accept().await?;
            Ok(Box::new(stream))
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = fs::remove_file(&self.path);
        }
    }

    pub async fn connect(address: &str) -> io::Result<Stream> {
        Ok(Box::new(UnixStream::connect(address).await?))
    }
}

#[cfg(windows)]
mod system {
    use std::{io, time::Duration};

    use tokio::net::windows::named_pipe::{ClientOptions, NamedPipeServer, ServerOptions};

    use super::Stream;

    /// All places of the pipe are taken for the moment.
    const ERROR_PIPE_BUSY: i32 = 231;

    /// With the default permissions of a pipe, only the user, administrators and Windows itself may
    /// write to it. The sandbox's token has none of these rights.
    pub struct Listener {
        name: String,
        next: NamedPipeServer,
    }

    impl Listener {
        pub fn open() -> io::Result<(Self, String)> {
            let id = uuid::Uuid::new_v4().simple();
            let name = format!(r"\\.\pipe\pony-{id}");
            let next = ServerOptions::new()
                .first_pipe_instance(true)
                .create(&name)?;
            let listener = Listener {
                name: name.clone(),
                next,
            };
            Ok((listener, name))
        }

        pub async fn accept(&mut self) -> io::Result<Stream> {
            self.next.connect().await?;
            // There always has to be a free place, or clients would find no pipe.
            let next = ServerOptions::new().create(&self.name)?;
            Ok(Box::new(std::mem::replace(&mut self.next, next)))
        }
    }

    pub async fn connect(address: &str) -> io::Result<Stream> {
        for _ in 0..50 {
            match ClientOptions::new().open(address) {
                Ok(pipe) => return Ok(Box::new(pipe)),
                Err(error) if error.raw_os_error() == Some(ERROR_PIPE_BUSY) => {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                Err(error) => return Err(error),
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}

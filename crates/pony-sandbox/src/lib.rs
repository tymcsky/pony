//! Limits what a command can touch, with what the operating system offers for it.
//!
//! A command in the sandbox can write only to the project, to its folder for downloaded tools, and to
//! a temporary folder of the session.
//! It can read what the user can read, except on Windows, where most of the user's own folder is
//! closed. Inside the project, the files that could make Git or Pony run something later stay
//! read-only. On Linux and macOS the network is off too.
//!
//! Commands that the person lets out of the sandbox get the same temporary folder, see
//! [`Sandbox::share_temp`], so that what they download can be used inside.
//!
//! | System | Method | Network |
//! |---|---|---|
//! | Linux | bubblewrap | off |
//! | macOS | Seatbelt | off |
//! | Windows | a restricted token, and a Windows user of its own | off after `pony sandbox --setup` |

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
#[path = "unsupported.rs"]
mod system;

#[cfg(not(windows))]
mod no_setup;
#[cfg(any(windows, test))]
mod paths;
#[cfg(any(windows, test))]
mod proxy;

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
    sync::Arc,
};

use tempfile::TempDir;

/// The first argument with which Pony starts itself to run a command on Windows.
pub const HELPER: &str = "__sandbox-exec";

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The project folder. All paths must be absolute, with their links resolved.
    pub root: PathBuf,
    /// Pony's own folder, which commands must never change.
    pub home: PathBuf,
    /// More folders that commands may write to.
    pub write: Vec<PathBuf>,
    /// Where commands keep the tools that they download for the project. It can be in `home`, and all
    /// copies of the project share it.
    pub tools: Option<PathBuf>,
    /// More folders that commands may read. Only Windows limits reading.
    pub read: Vec<PathBuf>,
    pub network: bool,
    /// Hosts that commands may reach although the network is off. Only Windows supports this. See
    /// [`check_host`].
    pub hosts: Vec<String>,
}

/// The variables that name the temporary folder.
const TEMP: [&str; 3] = ["TMPDIR", "TMP", "TEMP"];

/// The folder that is the temporary one for commands, whatever else is there outside.
const SHOWN_TEMP: Option<&str> = match cfg!(target_os = "linux") {
    true => Some("/tmp"),
    false => None,
};

#[derive(Debug)]
pub struct Sandbox {
    options: Options,
    own: Arc<Own>,
    system: system::System,
}

/// What belongs to the session, and goes away with it. All copies of the project share it.
#[derive(Debug)]
struct Own {
    /// Holds `temp`. The system may keep more folders for commands next to it.
    _folder: TempDir,
    temp: PathBuf,
}

impl Own {
    fn new() -> io::Result<Self> {
        let folder = tempfile::Builder::new().prefix("pony-").tempdir()?;
        // The paths of the project have no links either.
        let path = fs::canonicalize(folder.path())?;
        let temp = match path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
            Some(path) if !path.starts_with("UNC") => Path::new(path).join("temp"),
            _ => path.join("temp"),
        };
        fs::create_dir(&temp)?;
        Ok(Own {
            _folder: folder,
            temp,
        })
    }
}

/// How far commands are kept in the project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Keeps {
    /// They can reach other computers or change other files, or there is no sandbox.
    #[default]
    Little,
    /// They can change nothing else and reach no other computer, but they can read the user's files.
    Changes,
    /// They also see little of the user's own files.
    Everything,
}

impl Sandbox {
    /// Checks that the sandbox works here. The error says why it does not.
    pub fn new(options: Options) -> Result<Self, String> {
        let own = Own::new();
        let own = own.map_err(|error| format!("cannot create a temporary folder: {error}"))?;
        Self::with(options, Arc::new(own))
    }

    fn with(options: Options, own: Arc<Own>) -> Result<Self, String> {
        let system = system::System::new(&options, &own.temp)?;
        Ok(Sandbox {
            options,
            own,
            system,
        })
    }

    /// The same limits for a copy of the project in another folder. Commands there can also read the
    /// project. The temporary folder is the same one.
    pub fn for_copy(&self, root: PathBuf, project: PathBuf) -> Result<Self, String> {
        let mut options = self.options.clone();
        options.read.push(project);
        options.root = root;
        Self::with(options, self.own.clone())
    }

    /// Gives a command that runs outside the sandbox the temporary folder of the ones inside.
    /// Otherwise they could not find what it downloads there.
    pub fn share_temp(&self, command: &mut Command) {
        for name in TEMP {
            command.env(name, &self.own.temp);
        }
    }

    /// The temporary folder of the commands.
    pub fn temp(&self) -> &Path {
        &self.own.temp
    }

    /// How commands know this path. It is another one if it is in their temporary folder.
    pub fn shown(&self, path: &Path) -> PathBuf {
        let inside = SHOWN_TEMP.zip(path.strip_prefix(&self.own.temp).ok());
        inside.map_or_else(|| path.into(), |(temp, rest)| Path::new(temp).join(rest))
    }

    /// Where a file is that commands know by this path, if they see another folder there.
    pub fn behind(&self, path: &Path) -> Option<PathBuf> {
        let rest = path.strip_prefix(SHOWN_TEMP?).ok()?;
        Some(self.own.temp.join(rest))
    }

    /// The folder for downloaded tools.
    pub fn tools(&self) -> Option<&Path> {
        self.options.tools.as_deref()
    }

    /// A path in `text`, close to words about a failure, that commands cannot use because it is in a
    /// closed part of the user's own folder. Only Windows closes it.
    pub fn closed_path(&self, text: &str) -> Option<String> {
        self.system.closed_path(&self.options, &self.own.temp, text)
    }

    /// Whether commands are kept from the network.
    pub fn blocks_network(&self) -> bool {
        !self.options.network && self.system.network().is_ok()
    }

    /// Whether programs that use the system's own TLS, such as Windows' curl and PowerShell, cannot
    /// open secure connections although there is a network.
    pub fn breaks_system_tls(&self) -> bool {
        cfg!(windows) && !self.blocks_network()
    }

    /// Whether programs cannot write to a pipe that has the usual permissions of the system. On Windows,
    /// those name the user, and not an identity that a restricted program has.
    pub fn breaks_pipes(&self) -> bool {
        cfg!(windows)
    }

    /// Why commands can use the network, although the settings do not allow it.
    pub fn network_problem(&self) -> Option<&str> {
        match self.options.network {
            true => None,
            false => self.system.network().err(),
        }
    }

    /// The hosts that commands can reach although the network is off.
    pub fn hosts(&self) -> &[String] {
        match cfg!(windows) && self.blocks_network() {
            true => &self.options.hosts,
            false => &[],
        }
    }

    /// Whether commands are kept from most of the user's own folder.
    pub fn limits_reading(&self) -> bool {
        cfg!(windows)
    }

    /// Whether programs cannot use the accounts that the person is signed in to, because their settings
    /// are closed or the services are out of reach.
    pub fn hides_accounts(&self) -> bool {
        self.limits_reading() || self.blocks_network()
    }

    /// What it keeps in the project and its tools.
    pub fn keeps(&self) -> Keeps {
        let is_open =
            !self.blocks_network() || !self.hosts().is_empty() || !self.options.write.is_empty();
        match self.limits_reading() {
            _ if is_open => Keeps::Little,
            true => Keeps::Everything,
            false => Keeps::Changes,
        }
    }

    /// Gets the project ready. It has to be called before each command, and can take a while the
    /// first time in a large project on Windows.
    pub fn prepare(&self) -> io::Result<Guard> {
        let git = self.options.root.join(".git");
        if git.is_dir() {
            // Only a folder that exists can be made read-only.
            fs::create_dir_all(git.join("hooks"))?;
        }
        self.system
            .prepare(&self.options, &self.own.temp, &self.protected())?;
        Ok(Guard::new(&git))
    }

    /// A command that runs `program` in the sandbox, with the project as its folder.
    pub fn command(&self, program: &Path, args: &[OsString]) -> Command {
        let mut command = self
            .system
            .command(&self.options, &self.own.temp, &self.protected());
        command.arg(program).args(args);
        command.current_dir(&self.options.root);
        self.share_temp(&mut command);
        command
    }

    /// What must stay as it is, although it is in a folder that commands may write to.
    fn protected(&self) -> Vec<PathBuf> {
        let git = self.options.root.join(".git");
        let mut paths = vec![self.options.root.join(".pony")];
        let mut writable = self.options.write.iter().chain([&self.options.root]);
        if writable.any(|folder| self.options.home.starts_with(folder)) {
            paths.push(self.options.home.clone());
        }
        if git.is_dir() {
            // Git runs programs that these files name.
            let names = ["hooks", "config", "config.worktree", "commondir", "modules"];
            paths.extend(names.map(|name| git.join(name)));
        } else {
            // In a worktree this file says where the repository is.
            paths.push(git);
        }
        paths.retain(|path| path.exists());
        paths
    }
}

/// Files with which a command could point Git at settings of its own. They cannot be made read-only
/// while they do not exist, so they are removed if they appear.
#[derive(Debug)]
pub struct Guard(Vec<PathBuf>);

impl Guard {
    fn new(git: &Path) -> Self {
        let paths = ["commondir", "config.worktree"].map(|name| git.join(name));
        Guard(paths.into_iter().filter(|path| !path.exists()).collect())
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        for path in &self.0 {
            // Neither exists normally in the main folder of a repository.
            if path.symlink_metadata().is_ok() && fs::remove_file(path).is_err() {
                let _ = fs::remove_dir_all(path);
            }
        }
    }
}

/// Checks an entry of the allowed hosts: a name such as `crates.io`, or `*.crates.io` for all names
/// below it. Without a port, such as in `crates.io:8443`, it stands for the ports 80 and 443.
pub fn check_host(text: &str) -> Result<(), String> {
    let (name, port) = match text.split_once(':') {
        Some((name, port)) => (name, Some(port)),
        None => (text, None),
    };
    let name = name.strip_prefix("*.").unwrap_or(name);
    let letters = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    let fine = !name.is_empty() && !name.starts_with('.') && name.chars().all(letters);
    match fine && port.is_none_or(|port| port.parse::<u16>().is_ok()) {
        true => Ok(()),
        false => Err(format!(
            "invalid host `{text}`: use a name such as crates.io or *.crates.io"
        )),
    }
}

/// What the setup for blocking the network changes on this computer, or what removing it does.
pub fn describe_setup(remove: bool) -> io::Result<String> {
    system::describe_setup(remove)
}

/// Sets this computer up for blocking the network, or takes that back. `home` is Pony's own folder.
pub fn change_setup(remove: bool, home: &Path) -> io::Result<()> {
    if remove {
        system::close_folders(home)?;
    }
    system::change_setup(remove)
}

/// Runs the command that Pony handed to itself. It returns the exit code of the command.
pub fn run_helper(args: impl Iterator<Item = OsString>) -> io::Result<i32> {
    system::run_helper(args)
}

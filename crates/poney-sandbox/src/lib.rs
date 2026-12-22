//! Limits what a command can touch, with what the operating system offers for it.
//!
//! A command in the sandbox can write only to the project and to a temporary folder of its own. It
//! can read what the user can read, except on Windows, where most of the user's own folder is closed. Inside the project, the files that could make Git or Poney
//! run something later stay read-only. On Linux and macOS the network is off too.
//!
//! | System | Method | Network |
//! |---|---|---|
//! | Linux | bubblewrap | off |
//! | macOS | Seatbelt | off |
//! | Windows | a restricted token | not limited yet |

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

use std::{
    ffi::OsString,
    fs, io,
    path::{Path, PathBuf},
    process::Command,
};

use tempfile::TempDir;

/// The first argument with which Poney starts itself to run a command on Windows.
pub const HELPER: &str = "__sandbox-exec";

#[derive(Clone, Debug, Default)]
pub struct Options {
    /// The project folder. All paths must be absolute, with their links resolved.
    pub root: PathBuf,
    /// Poney's own folder, which commands must never change.
    pub home: PathBuf,
    /// More folders that commands may write to.
    pub write: Vec<PathBuf>,
    /// More folders that commands may read. Only Windows limits reading.
    pub read: Vec<PathBuf>,
    pub network: bool,
}

#[derive(Debug)]
pub struct Sandbox {
    options: Options,
    temp: TempDir,
    system: system::System,
}

impl Sandbox {
    /// Checks that the sandbox works here. The error says why it does not.
    pub fn new(options: Options) -> Result<Self, String> {
        let temp = tempfile::Builder::new().prefix("poney-").tempdir();
        let temp = temp.map_err(|error| format!("cannot create a temporary folder: {error}"))?;
        let system = system::System::new(&options, temp.path())?;
        Ok(Sandbox {
            options,
            temp,
            system,
        })
    }

    /// Whether commands are kept from the network.
    pub fn blocks_network(&self) -> bool {
        system::BLOCKS_NETWORK && !self.options.network
    }

    /// Whether commands are kept from most of the user's own folder.
    pub fn limits_reading(&self) -> bool {
        cfg!(windows)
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
            .prepare(&self.options, self.temp.path(), &self.protected())?;
        Ok(Guard::new(&git))
    }

    /// A command that runs `program` in the sandbox, with the project as its folder.
    pub fn command(&self, program: &Path, args: &[OsString]) -> Command {
        let mut command = self
            .system
            .command(&self.options, self.temp.path(), &self.protected());
        command.arg(program).args(args);
        command.current_dir(&self.options.root);
        let temp = system::temp_inside(self.temp.path());
        for name in ["TMPDIR", "TMP", "TEMP"] {
            command.env(name, temp);
        }
        command
    }

    /// What must stay as it is, although it is in a folder that commands may write to.
    fn protected(&self) -> Vec<PathBuf> {
        let git = self.options.root.join(".git");
        let mut paths = vec![self.options.root.join(".poney")];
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

/// Runs the command that Poney handed to itself. It returns the exit code of the command.
pub fn run_helper(args: impl Iterator<Item = OsString>) -> io::Result<i32> {
    system::run_helper(args)
}

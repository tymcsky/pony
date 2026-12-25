use std::{
    env,
    ffi::OsString,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::Options;

#[derive(Debug)]
pub struct System {
    bwrap: PathBuf,
}

impl System {
    pub fn new(options: &Options, temp: &Path) -> Result<Self, String> {
        let bwrap = find().ok_or(
            "bubblewrap is not installed. Install it, for example with `sudo apt install bubblewrap`",
        )?;
        let system = System { bwrap };
        let mut probe = system.command(options, temp, &[]);
        probe.args(["/bin/sh", "-c", ":"]).stdin(Stdio::null());
        match probe.output() {
            Ok(output) if output.status.success() => Ok(system),
            Ok(output) => {
                let message = String::from_utf8_lossy(&output.stderr);
                Err(format!("bubblewrap does not work here: {}", message.trim()))
            }
            Err(error) => Err(format!("cannot start bubblewrap: {error}")),
        }
    }

    pub fn network(&self) -> Result<(), &str> {
        Ok(())
    }

    pub fn pipes(&self) -> Result<(), &str> {
        Ok(())
    }

    pub fn prepare(&self, _: &Options, _: &Path, _: &[PathBuf]) -> io::Result<()> {
        Ok(())
    }

    pub fn closed_path(&self, _: &Options, _: &Path, _: &str) -> Option<String> {
        None
    }

    pub fn command(&self, options: &Options, temp: &Path, protected: &[PathBuf]) -> Command {
        let mut command = Command::new(&self.bwrap);
        // Without a terminal of its own, a command could type into Pony's.
        command.args(["--die-with-parent", "--new-session", "--cap-drop", "ALL"]);
        command.args(["--unshare-user", "--unshare-pid", "--unshare-ipc"]);
        command.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc"]);
        // The sockets in /run lead to services outside, such as Docker's.
        command.args(["--tmpfs", "/run"]);
        for path in ["/run/current-system", "/run/systemd/resolve"] {
            command.args(["--ro-bind-try", path, path]);
        }
        if !options.network {
            command.arg("--unshare-net");
        }
        // Some programs always use `/tmp`. The folder keeps its own path too, because commands
        // outside know it by that.
        command.arg("--bind").arg(temp).arg("/tmp");
        command.arg("--bind").arg(temp).arg(temp);
        for path in options.write.iter().chain([&options.root]) {
            command.arg("--bind-try").arg(path).arg(path);
        }
        // A folder that is mounted on itself cannot be moved away and replaced.
        let git = options.root.join(".git");
        if git.is_dir() {
            command.arg("--bind").arg(&git).arg(&git);
        }
        for path in protected {
            command.arg("--ro-bind").arg(path).arg(path);
        }
        // Pony's own folder can be protected, and holds this one.
        if let Some(tools) = &options.tools {
            command.arg("--bind-try").arg(tools).arg(tools);
        }
        command.arg("--chdir").arg(&options.root).arg("--");
        // Inside WSL, this leads to programs on the Windows side.
        command.env_remove("WSL_INTEROP");
        command
    }
}

fn find() -> Option<PathBuf> {
    let path = env::var_os("PATH").unwrap_or_default();
    let folders = env::split_paths(&path).filter(|folder| folder.is_absolute());
    [PathBuf::from("/usr/bin")]
        .into_iter()
        .chain(folders)
        .map(|folder| folder.join("bwrap"))
        .find(|file| file.is_file())
}

pub fn run_helper(_: impl Iterator<Item = OsString>) -> io::Result<i32> {
    Err(io::ErrorKind::Unsupported.into())
}

pub use crate::no_setup::*;

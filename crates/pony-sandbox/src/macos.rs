use std::{
    ffi::OsString,
    fmt::Write,
    io,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use crate::Options;

const PROGRAM: &str = "/usr/bin/sandbox-exec";

/// Everything that is not named here is refused. In particular, a command cannot reach the services
/// that start programs outside the sandbox.
const BASE: &str = r#"(version 1)
(deny default)
(allow process-exec*)
(allow process-fork)
(allow signal (target same-sandbox))
(allow process-info* (target same-sandbox))
(allow file-read*)
(allow file-write-data file-ioctl
  (literal "/dev/null") (literal "/dev/zero") (literal "/dev/dtracehelper"))
(deny file-read* file-write* (literal "/dev/tty") (regex #"^/dev/ttys"))
(allow sysctl-read)
(allow ipc-posix-sem)
(allow ipc-posix-shm*)
(allow user-preference-read)
(allow iokit-open (iokit-registry-entry-class "RootDomainUserClient"))
(allow mach-lookup
  (global-name "com.apple.cfprefsd.agent")
  (global-name "com.apple.cfprefsd.daemon")
  (global-name "com.apple.logd")
  (global-name "com.apple.system.logger")
  (global-name "com.apple.system.notification_center")
  (global-name "com.apple.system.opendirectoryd.libinfo")
  (global-name "com.apple.system.opendirectoryd.membership")
  (global-name "com.apple.PowerManagement.control"))
"#;

const NETWORK: &str = r#"(allow network*)
(allow system-socket)
(allow mach-lookup
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.dnssd.service")
  (global-name "com.apple.networkd")
  (global-name "com.apple.SecurityServer")
  (global-name "com.apple.trustd")
  (global-name "com.apple.trustd.agent"))
"#;

/// Pony's background process could approve calls for a command that reaches it.
const NO_DAEMON: &str = r##"(deny network-outbound (remote unix-socket (path-regex #"/pony-daemon-")))
"##;

#[derive(Debug)]
pub struct System;

impl System {
    pub fn new(options: &Options, temp: &Path) -> Result<Self, String> {
        let mut probe = System.command(options, temp, &[]);
        probe.args(["/bin/sh", "-c", ":"]).stdin(Stdio::null());
        match probe.output() {
            Ok(output) if output.status.success() => Ok(System),
            Ok(output) => {
                let message = String::from_utf8_lossy(&output.stderr);
                Err(format!(
                    "sandbox-exec does not work here: {}",
                    message.trim()
                ))
            }
            Err(error) => Err(format!("cannot start sandbox-exec: {error}")),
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
        let mut profile = String::from(BASE);
        let mut names = Vec::new();
        // Seatbelt compares paths without links, and the temporary folder is behind one.
        let temp = temp.canonicalize().unwrap_or_else(|_| temp.into());
        let mut name = |path: &Path| {
            let name = format!("P{}", names.len());
            let mut define = OsString::from(format!("{name}="));
            define.push(path);
            names.push(define);
            name
        };
        for path in options.write.iter().chain([&options.root, &temp]) {
            writeln!(
                profile,
                "(allow file-write* (subpath (param \"{}\")))",
                name(path)
            )
            .unwrap();
        }
        // The last rule that matches wins.
        for path in protected {
            writeln!(
                profile,
                "(deny file-write* (subpath (param \"{}\")))",
                name(path)
            )
            .unwrap();
        }
        // Pony's own folder can be protected, and holds this one.
        if let Some(tools) = &options.tools {
            writeln!(
                profile,
                "(allow file-write* (subpath (param \"{}\")))",
                name(tools)
            )
            .unwrap();
        }
        // Moving a folder away would also move what is protected in it.
        for path in [options.root.join(".git"), options.root.clone()] {
            writeln!(
                profile,
                "(deny file-write-unlink (literal (param \"{}\")))",
                name(&path)
            )
            .unwrap();
        }
        if options.network {
            profile.push_str(NETWORK);
            profile.push_str(NO_DAEMON);
        }
        let mut command = Command::new(PROGRAM);
        for define in names {
            command.arg("-D").arg(define);
        }
        command.arg("-p").arg(profile);
        command
    }
}

pub fn run_helper(_: impl Iterator<Item = OsString>) -> io::Result<i32> {
    Err(io::ErrorKind::Unsupported.into())
}

pub use crate::no_setup::*;

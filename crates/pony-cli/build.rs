//! Gives each build a version of its own: the number of commits so far, and the last one of them.
//! `apps/ui/scripts/version.mjs` does the same for the apps.

use std::{path::Path, process::Command};

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    let text = String::from_utf8(output.stdout).ok()?;
    output.status.success().then(|| text.trim().to_owned())
}

fn version() -> Option<String> {
    // The source could also be a copy inside of another repository.
    let top = git(&["rev-parse", "--show-toplevel"])?;
    if !Path::new(&top).join("crates/pony-cli/build.rs").is_file() {
        return None;
    }
    // This file grows with each commit and each change to another branch.
    let log = git(&["rev-parse", "--git-path", "logs/HEAD"])?;
    if Path::new(&log).is_file() {
        println!("cargo::rerun-if-changed={log}");
    }
    let commit = git(&["log", "-1", "--format=%h, %cs"])?;
    // A shallow copy of the repository does not know how many there are.
    let count = match git(&["rev-parse", "--is-shallow-repository"])?.as_str() {
        "false" => git(&["rev-list", "--count", "HEAD"])?,
        _ => "0".into(),
    };
    let (major, minor) = (
        env!("CARGO_PKG_VERSION_MAJOR"),
        env!("CARGO_PKG_VERSION_MINOR"),
    );
    Some(format!("{major}.{minor}.{count} ({commit})"))
}

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let version = version().unwrap_or_else(|| env!("CARGO_PKG_VERSION").into());
    println!("cargo::rustc-env=PONY_VERSION={version}");
}

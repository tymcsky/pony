//! Whoever reads the output of a command must not wait for the programs that it leaves running.

use std::{
    io::Read,
    process::{Command, Output, Stdio},
    sync::mpsc,
    thread,
    time::Duration,
};

use tempfile::TempDir;

#[test]
fn the_output_ends_with_the_command() {
    let dir = TempDir::new().unwrap();
    let pony = |args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_pony"));
        command
            .args(args)
            .current_dir(dir.path())
            .env("PONY_HOME", dir.path().join("home"))
            .stdin(Stdio::null());
        command
    };
    // This starts the background process.
    let mut child = pony(&["schedule"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let (mut output, mut errors) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let (sender, ended) = mpsc::channel();
    thread::spawn(move || {
        let mut text = String::new();
        output.read_to_string(&mut text).unwrap();
        errors.read_to_string(&mut text).unwrap();
        // Nobody listens any more if this took too long.
        let _ = sender.send(text);
    });
    assert!(child.wait().unwrap().success());
    let ended = ended.recv_timeout(Duration::from_secs(10));

    // This also shows that the process was still there.
    let Output { stdout, .. } = pony(&["daemon", "stop"]).output().unwrap();
    let stopped = String::from_utf8(stdout).unwrap();
    assert!(stopped.contains("Stopped"), "{stopped}");
    ended.expect("the background process holds the output open");
}

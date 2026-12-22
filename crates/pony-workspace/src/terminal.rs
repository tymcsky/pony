//! Terminals that the user types into.

use std::{
    collections::{BTreeMap, HashMap},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    thread,
    time::Duration,
};

use pony_tools::Shell;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use serde::{Deserialize, Serialize};

/// How much output is kept for a client that connects later.
const MAX_KEPT: usize = 256 * 1024;

/// Windows asks this before it starts anything in a terminal, and waits for the answer. Nobody may be
/// looking at the terminal yet.
const WHERE_IS_THE_CURSOR: &str = "\x1b[6n";

/// A program with its arguments, instead of the user's shell.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Size {
    pub cols: u16,
    pub rows: u16,
}

impl From<Size> for PtySize {
    fn from(size: Size) -> Self {
        PtySize {
            cols: size.cols.max(2),
            rows: size.rows.max(1),
            pixel_width: 0,
            pixel_height: 0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Event {
    Output {
        terminal_id: String,
        text: String,
        /// How many bytes of output there have been, with these.
        end: u64,
    },
    Exited {
        terminal_id: String,
        code: u32,
    },
}

/// What a terminal has shown so far. Events with a smaller `end` are already part of it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attached {
    pub text: String,
    pub end: u64,
}

#[derive(Default)]
struct Output {
    kept: String,
    end: u64,
}

struct Terminal {
    writer: Mutex<Box<dyn Write + Send>>,
    /// Closing it ends everything that still runs in the terminal.
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    killer: Mutex<Box<dyn ChildKiller + Send + Sync>>,
    output: Mutex<Output>,
}

type Listener = Arc<dyn Fn(Event) + Send + Sync>;

/// All open terminals. They end when this is dropped.
pub struct Terminals {
    open: Arc<Mutex<HashMap<String, Arc<Terminal>>>>,
    next: AtomicU64,
    listener: Listener,
}

impl Terminals {
    pub fn new(listener: impl Fn(Event) + Send + Sync + 'static) -> Self {
        Terminals {
            open: Arc::default(),
            next: AtomicU64::new(1),
            listener: Arc::new(listener),
        }
    }

    /// Opens a terminal with the user's shell, or with a command. Returns its identifier.
    pub fn open(&self, cwd: &Path, size: Size, command: Option<Command>) -> Result<String, String> {
        let command = command.unwrap_or_else(user_shell);
        let name = command.program.clone();
        let cannot = |error: anyhow::Error| format!("Cannot start {name}: {error}");
        let pair = native_pty_system().openpty(size.into()).map_err(cannot)?;
        let mut builder = builder(&command, cwd);
        builder.cwd(cwd);
        let mut child = pair.slave.spawn_command(builder).map_err(cannot)?;
        // The output only ends once nobody holds this side any more.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(cannot)?;
        let terminal = Arc::new(Terminal {
            writer: Mutex::new(pair.master.take_writer().map_err(cannot)?),
            master: Mutex::new(Some(pair.master)),
            killer: Mutex::new(child.clone_killer()),
            output: Mutex::default(),
        });
        let id = self.next.fetch_add(1, Ordering::Relaxed).to_string();
        self.open
            .lock()
            .unwrap()
            .insert(id.clone(), terminal.clone());

        let (listener, reading, terminal_id) =
            (self.listener.clone(), terminal.clone(), id.clone());
        let output = thread::spawn(move || {
            let mut buffer = vec![0; 32 * 1024];
            let mut rest = Vec::new();
            let mut asked = !cfg!(windows);
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                rest.extend_from_slice(&buffer[..count]);
                let mut text = take_text(&mut rest);
                if !asked && text.contains(WHERE_IS_THE_CURSOR) {
                    asked = true;
                    text = text.replacen(WHERE_IS_THE_CURSOR, "", 1);
                    let mut writer = reading.writer.lock().unwrap();
                    let _ = writer.write_all(b"\x1b[1;1R").and_then(|()| writer.flush());
                }
                if text.is_empty() {
                    continue;
                }
                let end = {
                    let mut output = reading.output.lock().unwrap();
                    output.end += text.len() as u64;
                    output.kept.push_str(&text);
                    shorten(&mut output.kept);
                    output.end
                };
                listener(Event::Output {
                    terminal_id: terminal_id.clone(),
                    text,
                    end,
                });
            }
        });
        let (listener, open, terminal_id) = (self.listener.clone(), self.open.clone(), id.clone());
        thread::spawn(move || {
            let code = child.wait().map_or(1, |status| status.exit_code());
            // Windows keeps the output open until the terminal is closed, so give it a moment to
            // deliver the last part first.
            thread::sleep(Duration::from_millis(150));
            drop(terminal.master.lock().unwrap().take());
            let patience = std::time::Instant::now();
            while !output.is_finished() && patience.elapsed() < Duration::from_secs(1) {
                thread::sleep(Duration::from_millis(10));
            }
            open.lock().unwrap().remove(&terminal_id);
            listener(Event::Exited { terminal_id, code });
        });
        Ok(id)
    }

    fn get(&self, id: &str) -> Result<Arc<Terminal>, String> {
        let open = self.open.lock().unwrap();
        open.get(id)
            .cloned()
            .ok_or_else(|| "The terminal has ended.".into())
    }

    pub fn attach(&self, id: &str) -> Result<Attached, String> {
        let terminal = self.get(id)?;
        let output = terminal.output.lock().unwrap();
        Ok(Attached {
            text: output.kept.clone(),
            end: output.end,
        })
    }

    pub fn write(&self, id: &str, text: &str) -> Result<(), String> {
        let terminal = self.get(id)?;
        let mut writer = terminal.writer.lock().unwrap();
        let done = writer
            .write_all(text.as_bytes())
            .and_then(|()| writer.flush());
        done.map_err(|error| error.to_string())
    }

    pub fn resize(&self, id: &str, size: Size) -> Result<(), String> {
        match &*self.get(id)?.master.lock().unwrap() {
            Some(master) => master
                .resize(size.into())
                .map_err(|error| error.to_string()),
            None => Ok(()),
        }
    }

    /// Ends the terminal and what runs in it. [`Event::Exited`] follows.
    pub fn close(&self, id: &str) {
        if let Ok(terminal) = self.get(id) {
            terminal.close();
        }
    }
}

impl Terminal {
    fn close(&self) {
        let _ = self.killer.lock().unwrap().kill();
        drop(self.master.lock().unwrap().take());
    }
}

impl Drop for Terminals {
    fn drop(&mut self) {
        for terminal in self.open.lock().unwrap().values() {
            terminal.close();
        }
    }
}

fn user_shell() -> Command {
    let program = match std::env::var("SHELL") {
        Ok(shell) if cfg!(unix) && Path::new(&shell).is_file() => shell,
        _ => Shell::detect().program.to_string_lossy().into_owned(),
    };
    let args = match cfg!(windows) {
        true => vec!["-NoLogo".into()],
        false => Vec::new(),
    };
    Command {
        program,
        args,
        env: BTreeMap::new(),
    }
}

fn builder(command: &Command, cwd: &Path) -> CommandBuilder {
    let found = which::which_in(&command.program, std::env::var_os("PATH"), cwd);
    let program = found.unwrap_or_else(|_| PathBuf::from(&command.program));
    let script = program.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("cmd") || extension.eq_ignore_ascii_case("bat")
    });
    // On Windows, tools such as npm are scripts that only `cmd` can run.
    let mut builder = match cfg!(windows) && script {
        true => {
            let mut builder = CommandBuilder::new("cmd.exe");
            builder.args(["/d", "/c"]);
            // By its name, because `cmd` takes the quotes off a path with spaces.
            builder.arg(&command.program);
            builder
        }
        false => CommandBuilder::new(program),
    };
    builder.args(&command.args);
    if cfg!(unix) {
        builder.env("TERM", "xterm-256color");
        builder.env("COLORTERM", "truecolor");
    }
    for (name, value) in &command.env {
        builder.env(name, value);
    }
    builder
}

/// Takes all complete characters. A character can be cut in two by the end of a read.
fn take_text(bytes: &mut Vec<u8>) -> String {
    let complete = match std::str::from_utf8(bytes) {
        Err(error) if error.error_len().is_none() => error.valid_up_to(),
        _ => match bytes.utf8_chunks().last() {
            // The end can also be cut after something that is not valid at all.
            Some(last) if (1..4).contains(&last.invalid().len()) && is_cut(last.invalid()) => {
                bytes.len() - last.invalid().len()
            }
            _ => bytes.len(),
        },
    };
    let rest = bytes.split_off(complete);
    let text = String::from_utf8_lossy(bytes).into_owned();
    *bytes = rest;
    text
}

fn is_cut(bytes: &[u8]) -> bool {
    std::str::from_utf8(bytes).is_err_and(|error| error.error_len().is_none())
}

fn shorten(kept: &mut String) {
    if kept.len() > MAX_KEPT {
        let from = kept.len() - MAX_KEPT / 2;
        // A line that is cut in the middle could start inside a color code.
        let line = kept.as_bytes()[from..]
            .iter()
            .position(|byte| *byte == b'\n');
        let from = match line {
            Some(line) => from + line + 1,
            None => (from..=kept.len())
                .find(|at| kept.is_char_boundary(*at))
                .unwrap(),
        };
        kept.drain(..from);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    const SIZE: Size = Size { cols: 80, rows: 24 };

    fn terminals() -> (Terminals, mpsc::Receiver<Event>) {
        let (sender, receiver) = mpsc::channel();
        let terminals = Terminals::new(move |event| {
            let _ = sender.send(event);
        });
        (terminals, receiver)
    }

    /// Collects the output until the terminal ends.
    fn finish(events: &mpsc::Receiver<Event>) -> (String, u32) {
        let mut all = String::new();
        loop {
            match events.recv_timeout(Duration::from_secs(30)).unwrap() {
                Event::Output { text, .. } => all.push_str(&text),
                Event::Exited { code, .. } => return (all, code),
            }
        }
    }

    #[test]
    fn a_shell_answers_and_ends() {
        let folder = tempfile::tempdir().unwrap();
        let (terminals, events) = terminals();
        let id = terminals.open(folder.path(), SIZE, None).unwrap();
        terminals
            .resize(
                &id,
                Size {
                    cols: 100,
                    rows: 30,
                },
            )
            .unwrap();
        terminals.write(&id, "echo \"a$(1+1)b\"; exit 3\r").unwrap();
        let (_, code) = finish(&events);
        assert_eq!(code, 3);
        assert!(terminals.write(&id, "x").is_err());
    }

    #[test]
    fn a_command_runs_in_its_folder_with_its_variables() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("here.txt"), "").unwrap();
        let (terminals, events) = terminals();
        let (program, args) = match cfg!(windows) {
            true => ("cmd", ["/c", "dir /b & echo %PONY_TEST%"]),
            false => ("sh", ["-c", "ls; echo $PONY_TEST"]),
        };
        let command = Command {
            program: program.into(),
            args: args.map(String::from).to_vec(),
            env: [("PONY_TEST".into(), "value".into())].into(),
        };
        terminals.open(folder.path(), SIZE, Some(command)).unwrap();
        let (text, code) = finish(&events);
        assert!(
            text.contains("here.txt") && text.contains("value"),
            "{text}"
        );
        assert_eq!(code, 0);
    }

    #[test]
    fn closing_ends_what_runs() {
        let folder = tempfile::tempdir().unwrap();
        let (terminals, events) = terminals();
        let id = terminals.open(folder.path(), SIZE, None).unwrap();
        terminals.write(&id, "sleep 60\r").unwrap();
        thread::sleep(Duration::from_millis(500));
        assert!(terminals.attach(&id).unwrap().end > 0);
        terminals.close(&id);
        finish(&events);
        assert!(terminals.attach(&id).is_err());
    }

    #[test]
    fn characters_are_never_cut() {
        let mut bytes = "aü".as_bytes()[..2].to_vec();
        assert_eq!(take_text(&mut bytes), "a");
        bytes.extend(&"ü".as_bytes()[1..]);
        assert_eq!(take_text(&mut bytes), "ü");
        let mut bytes = b"a\xffb\xc3".to_vec();
        assert_eq!(take_text(&mut bytes), "a\u{fffd}b");
        assert_eq!(bytes, b"\xc3");
    }

    #[test]
    fn old_output_is_dropped_at_a_line() {
        let mut kept = "0123456789\n".repeat(MAX_KEPT / 11 + 2);
        shorten(&mut kept);
        assert!(kept.starts_with("0123") && kept.len() <= MAX_KEPT / 2);
    }
}

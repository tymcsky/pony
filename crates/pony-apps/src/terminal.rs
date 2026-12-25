//! A program in a terminal, also one that fills the whole screen.

use std::{
    io::{Read, Write},
    num::NonZero,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::time::sleep;

use crate::{App, Do, Look, Step, keys::Chord, parse_size};

/// Lines that have left the screen, for programs that just print.
const SCROLLBACK: usize = 400;
/// The screen counts as finished if nothing was printed for this long.
const QUIET: Duration = Duration::from_millis(350);
/// The same if nothing was printed since the last input. Most programs answer in some way, and a look that
/// comes too early would say that the key did nothing.
const ANSWER_TIME: Duration = Duration::from_secs(1);
const SETTLE_TIME: Duration = Duration::from_secs(4);
/// A program that has printed nothing yet gets more time, because it may still be built.
const START_TIME: Duration = Duration::from_secs(20);

pub struct Terminal {
    screen: Arc<Mutex<Screen>>,
    writer: Box<dyn Write + Send>,
    /// Closing it ends what still runs in the terminal.
    master: Option<Box<dyn MasterPty + Send>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    /// When it last got something to react to.
    sent: Instant,
    /// How the last look was.
    before: Option<String>,
}

struct Screen {
    parser: vt100::Parser<Questions>,
    changed: Instant,
    printed: bool,
    ended: Option<u32>,
}

/// Collects what the terminal has to answer.
#[derive(Default)]
struct Questions(Vec<u8>);

impl vt100::Callbacks for Questions {
    fn unhandled_csi(
        &mut self,
        screen: &mut vt100::Screen,
        start: Option<u8>,
        _: Option<u8>,
        params: &[&[u16]],
        end: char,
    ) {
        let first = params.first().and_then(|param| param.first()).copied();
        match (start, first, end) {
            // Windows asks where the cursor is before it starts anything, and waits.
            (None, Some(6), 'n') => {
                let (row, column) = screen.cursor_position();
                let answer = format!("\x1b[{};{}R", row + 1, column + 1);
                self.0.extend_from_slice(answer.as_bytes());
            }
            (None, None | Some(0), 'c') => self.0.extend_from_slice(b"\x1b[?1;2c"),
            _ => {}
        }
    }
}

fn not_zero(number: u16) -> NonZero<u16> {
    NonZero::new(number).unwrap_or(NonZero::<u16>::MIN)
}

impl Terminal {
    /// Starts a command in a terminal of `size` columns and rows.
    pub fn open(
        command: &std::process::Command,
        folder: &Path,
        (columns, rows): (u32, u32),
    ) -> Result<Self, String> {
        let cannot = |error: anyhow::Error| format!("Cannot start it in a terminal: {error}");
        let size = PtySize {
            cols: columns.clamp(20, 300) as u16,
            rows: rows.clamp(5, 100) as u16,
            pixel_width: 0,
            pixel_height: 0,
        };
        let pair = native_pty_system().openpty(size).map_err(cannot)?;
        let mut builder = CommandBuilder::new(command.get_program());
        builder.args(command.get_args());
        builder.cwd(folder);
        for (name, value) in command.get_envs() {
            match value {
                Some(value) => builder.env(name, value),
                None => builder.env_remove(name),
            }
        }
        builder.env_remove("NO_COLOR");
        if cfg!(unix) {
            builder.env("TERM", "xterm-256color");
        }
        let mut child = pair.slave.spawn_command(builder).map_err(cannot)?;
        // The output only ends once nobody holds this side any more.
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().map_err(cannot)?;
        let writer = pair.master.take_writer().map_err(cannot)?;
        let screen = Arc::new(Mutex::new(Screen {
            parser: vt100::Parser::new_with_callbacks(
                not_zero(size.rows),
                not_zero(size.cols),
                SCROLLBACK,
                Questions::default(),
            ),
            changed: Instant::now(),
            printed: false,
            ended: None,
        }));
        let terminal = Terminal {
            screen: screen.clone(),
            writer,
            master: Some(pair.master),
            killer: child.clone_killer(),
            sent: Instant::now(),
            before: None,
        };
        let reading = screen.clone();
        std::thread::spawn(move || {
            let mut buffer = vec![0; 32 * 1024];
            while let Ok(count @ 1..) = reader.read(&mut buffer) {
                let mut screen = reading.lock().unwrap();
                screen.parser.process(&buffer[..count]);
                screen.changed = Instant::now();
                screen.printed = true;
            }
        });
        std::thread::spawn(move || {
            let code = child.wait().map_or(1, |status| status.exit_code());
            screen.lock().unwrap().ended = Some(code);
        });
        Ok(terminal)
    }

    /// Answers what the program asked the terminal.
    fn answer(&mut self) {
        let mut screen = self.screen.lock().unwrap();
        let answer = std::mem::take(&mut screen.parser.callbacks_mut().0);
        drop(screen);
        if !answer.is_empty() {
            let _ = self.writer.write_all(&answer);
            let _ = self.writer.flush();
        }
    }

    async fn settle(&mut self) {
        let started = Instant::now();
        loop {
            self.answer();
            {
                let screen = self.screen.lock().unwrap();
                let quiet = match screen.changed > self.sent {
                    true => screen.changed.elapsed() >= QUIET,
                    false => self.sent.elapsed() >= ANSWER_TIME,
                };
                let empty = !screen.printed || screen.parser.screen().contents().trim().is_empty();
                let limit = if empty { START_TIME } else { SETTLE_TIME };
                let done = screen.ended.is_some() || !empty;
                if (quiet && done) || started.elapsed() > limit {
                    return;
                }
            }
            sleep(Duration::from_millis(30)).await;
        }
    }

    fn sends_other_arrows(&self) -> bool {
        let screen = self.screen.lock().unwrap();
        screen.parser.screen().application_cursor()
    }

    fn send(&mut self, text: &str) -> Result<(), String> {
        if let Some(code) = self.screen.lock().unwrap().ended {
            return Err(format!("The program has ended with exit code {code}."));
        }
        self.sent = Instant::now();
        let sent = self.writer.write_all(text.as_bytes());
        let sent = sent.and_then(|()| self.writer.flush());
        sent.map_err(|error| format!("The program takes no input: {error}"))
    }
}

#[async_trait]
impl App for Terminal {
    async fn step(&mut self, step: &Step) -> Result<Option<String>, String> {
        match step.action {
            Do::Type => {
                let text = step.value.as_deref().unwrap_or_default();
                self.send(&text.replace("\r\n", "\r").replace('\n', "\r"))?;
            }
            Do::Press => {
                let chord = Chord::parse(step.value()?)?;
                let mut keys = chord.sequence()?;
                // Many programs ask for another code for the arrows.
                if self.sends_other_arrows()
                    && keys.len() == 3
                    && matches!(keys.as_bytes()[2], b'A'..=b'D' | b'H' | b'F')
                {
                    keys = keys.replace('[', "O");
                }
                if keys.is_empty() {
                    return Err("A terminal cannot get this key alone.".into());
                }
                // A key that is held down comes again and again.
                let until = Instant::now() + step.seconds(0.0);
                loop {
                    self.send(&keys)?;
                    if Instant::now() >= until {
                        break;
                    }
                    sleep(Duration::from_millis(50)).await;
                }
            }
            Do::Wait => {
                let until = Instant::now() + step.seconds(1.0);
                while Instant::now() < until {
                    self.answer();
                    sleep(Duration::from_millis(30)).await;
                }
                return Ok(None);
            }
            Do::Resize => {
                let (columns, rows) = parse_size(step.value()?)?;
                let (cols, rows) = (columns.clamp(2, 300) as u16, rows.clamp(1, 100) as u16);
                if let Some(master) = &self.master {
                    let size = PtySize {
                        rows,
                        cols,
                        pixel_width: 0,
                        pixel_height: 0,
                    };
                    master.resize(size).map_err(|error| error.to_string())?;
                }
                let mut screen = self.screen.lock().unwrap();
                screen
                    .parser
                    .screen_mut()
                    .set_size(not_zero(rows), not_zero(cols));
            }
            Do::Close => {}
            _ => {
                return Err(
                    "A program in a terminal only takes type, press, wait, resize and \
                            close."
                        .into(),
                );
            }
        }
        // Let it react to one key before the next one comes.
        sleep(Duration::from_millis(60)).await;
        self.answer();
        Ok(None)
    }

    async fn look(&mut self, max: usize, _: bool) -> Result<Look, String> {
        self.settle().await;
        let mut screen = self.screen.lock().unwrap();
        let ended = screen.ended;
        let view = screen.parser.screen_mut();
        let (rows, columns) = view.size();
        let title = match view.alternate_screen() {
            true => " (it uses the whole screen)",
            false => "",
        };
        let mut text = view.contents().trim_end().to_owned();
        if !view.alternate_screen() {
            text = with_scrollback(view, text, max);
        }
        let (row, column) = view.cursor_position();
        let mut look = format!("Terminal with {columns} columns and {rows} rows{title}:\n");
        look.push_str(match text.is_empty() {
            true => "(nothing is on the screen)",
            false => &text,
        });
        if !view.hide_cursor() && ended.is_none() {
            let (row, column) = (row + 1, column + 1);
            look.push_str(&format!("\n\nThe cursor is in row {row}, column {column}."));
        }
        match ended {
            Some(code) => {
                look.push_str(&format!("\n\nThe program has ended with exit code {code}."))
            }
            None if self.before.as_ref() == Some(&text) => {
                look.push_str("\n\nNothing changed since the last look.");
            }
            None => {}
        }
        self.before = Some(text);
        Ok(Look {
            text: look,
            ..Look::default()
        })
    }
}

/// Puts the lines before the screen in front of it, as many as fit into `max` bytes.
fn with_scrollback(view: &mut vt100::Screen, mut text: String, max: usize) -> String {
    let rows = usize::from(view.size().0.get());
    view.set_scrollback(usize::MAX);
    let above = view.scrollback();
    let mut at = above.min(rows);
    let mut before = 0;
    while at > 0 {
        view.set_scrollback(at);
        let page = view.contents();
        // The end of the page can be there already.
        let new: Vec<_> = page.lines().take(at - before).collect();
        let page = new.join("\n");
        if text.len() + page.len() > max {
            text = format!("[earlier lines left out]\n{text}");
            break;
        }
        text = format!("{page}\n{text}");
        if at == above {
            break;
        }
        before = at;
        at = (at + rows).min(above);
    }
    view.set_scrollback(0);
    text
}

impl Drop for Terminal {
    fn drop(&mut self) {
        let _ = self.killer.kill();
        drop(self.master.take());
    }
}

#[cfg(all(test, unix))]
mod tests {
    use serde_json::json;

    use super::*;

    fn open(script: &str) -> Terminal {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", script]);
        Terminal::open(&command, Path::new("/"), (60, 10)).unwrap()
    }

    async fn step(terminal: &mut Terminal, step: serde_json::Value) -> Result<(), String> {
        let step: Step = serde_json::from_value(step).unwrap();
        terminal.step(&step).await.map(drop)
    }

    #[tokio::test]
    async fn a_program_can_ask_and_gets_an_answer() {
        let mut app = open("printf 'Name? '; read name; echo \"Hello $name\"; exit 3");
        let text = app.look(4000, false).await.unwrap().text;
        assert!(
            text.contains("Name?") && text.contains("row 1, column 7"),
            "{text}"
        );
        step(&mut app, json!({"action": "type", "value": "Ann\n"}))
            .await
            .unwrap();
        let text = app.look(4000, false).await.unwrap().text;
        assert!(
            text.contains("Hello Ann") && text.contains("exit code 3"),
            "{text}"
        );
        let error = step(&mut app, json!({"action": "press", "value": "q"})).await;
        assert!(error.unwrap_err().contains("has ended"));
        let error = step(&mut app, json!({"action": "click", "target": "OK"})).await;
        assert!(error.unwrap_err().contains("only takes"));
    }

    #[tokio::test]
    async fn a_full_screen_shows_what_is_on_it_now() {
        let mut app = open(
            "stty raw -echo; printf '\\033[?1049h\\033[?1hfirst'; k=$(dd bs=3 count=1 2>/dev/null); \
             printf '\\033[2J\\033[3;5Hgot %s' \"$(printf %s \"$k\" | od -An -c | tr -d ' ')\"; \
             sleep 30",
        );
        let text = app.look(4000, false).await.unwrap().text;
        assert!(
            text.contains("whole screen") && text.contains("first"),
            "{text}"
        );
        step(&mut app, json!({"action": "press", "value": "Down"}))
            .await
            .unwrap();
        let text = app.look(4000, false).await.unwrap().text;
        assert!(
            text.contains("got 033OB") && !text.contains("first"),
            "{text}"
        );
        let text = app.look(4000, false).await.unwrap().text;
        assert!(text.contains("Nothing changed"), "{text}");
    }

    #[tokio::test]
    async fn a_look_waits_for_a_slow_answer() {
        let mut app = open(
            "stty raw -echo; printf ready; dd bs=1 count=1 >/dev/null 2>&1; sleep 0.5; printf slow; sleep 30",
        );
        let text = app.look(4000, false).await.unwrap().text;
        assert!(text.contains("ready"), "{text}");
        step(&mut app, json!({"action": "press", "value": "x"}))
            .await
            .unwrap();
        let text = app.look(4000, false).await.unwrap().text;
        assert!(text.contains("slow"), "{text}");
    }

    #[tokio::test]
    async fn lines_that_left_the_screen_are_kept() {
        let mut app = open("seq 1 45");
        let text = app.look(4000, false).await.unwrap().text;
        let numbers: Vec<_> = text
            .lines()
            .filter_map(|line| line.trim().parse::<u32>().ok())
            .collect();
        assert_eq!(numbers, (1..=45).collect::<Vec<_>>(), "{text}");
        let text = open("seq 1 45").look(40, false).await.unwrap().text;
        assert!(
            text.contains("earlier lines left out") && text.contains("45"),
            "{text}"
        );
    }
}

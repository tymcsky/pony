//! Commands that go on while the agent does something else.

use std::{
    sync::{
        Arc, Mutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use pony_sandbox::Guard;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{process::Command, sync::watch};
use tokio_util::sync::CancellationToken;

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip,
    downloads::Downloads,
    parse,
    process::{self, End, Live},
    shell::without_colors,
};

/// Only the end of longer output is kept.
const MAX_KEPT_BYTES: usize = 1024 * 1024;
/// How much of its end the user sees.
const MAX_SHOWN_BYTES: usize = 100_000;
const MAX_OUTPUT_BYTES: usize = 20_000;
const MAX_WAIT: u64 = 600;
const MAX_RUNNING: usize = 16;

type Listener = Box<dyn Fn(String) + Send + Sync>;

/// The background commands of a session. They end with it.
#[derive(Default)]
pub struct Background {
    jobs: Mutex<Vec<Arc<Job>>>,
    closing: CancellationToken,
    listener: Arc<OnceLock<Listener>>,
    /// Whether the end of a command starts a turn of the model.
    starts_turns: AtomicBool,
}

struct Job {
    id: usize,
    title: String,
    output: Mutex<Output>,
    /// How the command ended. `None` while it runs.
    end: watch::Sender<Option<String>>,
    /// Whether the model knows that it ended.
    reported: AtomicBool,
    cancel: CancellationToken,
}

#[derive(Default)]
struct Output {
    /// The end of everything that the command printed.
    kept: Vec<u8>,
    /// How many bytes it printed.
    printed: usize,
    /// How many of them the model has read, or can no longer read.
    read: usize,
}

/// What a command printed, for the user. It does not count as read by the model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobOutput {
    /// The end of it.
    pub text: String,
    /// How many bytes the command printed in all.
    pub printed: usize,
    /// Whether the start is missing in `text`.
    pub is_cut: bool,
    /// `None` while the command runs.
    pub end: Option<String>,
}

/// One line of a list of background commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSummary {
    pub id: usize,
    pub title: String,
    /// `None` while the command runs.
    pub end: Option<String>,
}

impl Job {
    async fn follow(
        self: Arc<Self>,
        mut live: Live,
        guard: Option<Guard>,
        downloads: Option<Downloads>,
        listener: Arc<OnceLock<Listener>>,
    ) {
        let _guard = guard;
        while let Some(chunk) = live.output.recv().await {
            self.output.lock().unwrap().add(&chunk);
        }
        let end = match live.end.await.unwrap_or_else(|error| Err(error.into())) {
            Ok(End::Exited(status)) => match status.code() {
                Some(code) => format!("exit code {code}"),
                None => status.to_string(),
            },
            Ok(End::TimedOut | End::Cancelled) => "stopped".into(),
            Err(error) => format!("could not run: {error}"),
        };
        let end = match downloads.and_then(|downloads| downloads.problem()) {
            Some(problem) => format!("{end}, but {problem}"),
            None => end,
        };
        let message = format!(
            "Background command {} ended ({end}): {}",
            self.id, self.title
        );
        // This comes first, so that whoever listens can see the end.
        self.end.send_replace(Some(end));
        if !self.cancel.is_cancelled()
            && let Some(listener) = listener.get()
        {
            listener(message);
        }
    }
}

impl Background {
    /// Calls `listener` with a message whenever a command ends by itself.
    pub fn on_end(&self, listener: impl Fn(String) + Send + Sync + 'static) {
        let _ = self.listener.set(Box::new(listener));
    }

    /// From now on, the model is told that the end of a command starts a turn.
    pub fn starts_turns(&self) {
        self.starts_turns.store(true, Ordering::Relaxed);
    }

    /// Tells the model how it learns of the end of a command.
    pub(crate) fn how_to_wait(&self) -> &'static str {
        match self.starts_turns.load(Ordering::Relaxed) {
            true => {
                "You are told when it ends. If you have nothing else to do until then, end your \
                 turn: a new one starts by itself. To wait only a short time, use \
                 background_output with wait_seconds."
            }
            false => {
                "While you work, you are told when it ends. If you need its result, wait for its \
                 end with background_output and wait_seconds before you end your turn, because \
                 nothing goes on after that."
            }
        }
    }

    pub(crate) fn start(
        &self,
        command: Command,
        title: String,
        guard: Option<Guard>,
        downloads: Option<Downloads>,
    ) -> Result<usize, String> {
        let cancel = self.cancel_token();
        let follow = (guard, downloads);
        self.add(title, Output::default(), cancel.clone(), follow, || {
            process::start(command, cancel)
        })
    }

    /// Ends with the session.
    pub(crate) fn cancel_token(&self) -> CancellationToken {
        self.closing.child_token()
    }

    /// Takes over a command that runs already. The model has seen what it `printed`. If there is no
    /// place for it, it is stopped.
    pub(crate) fn adopt(
        &self,
        live: Live,
        title: String,
        printed: Vec<u8>,
        cancel: CancellationToken,
        follow: (Option<Guard>, Option<Downloads>),
    ) -> Result<usize, String> {
        let mut output = Output::default();
        output.add(&printed);
        output.read = output.printed;
        let added = self.add(title, output, cancel.clone(), follow, || live);
        added.inspect_err(|_| cancel.cancel())
    }

    /// Adds a command to the list and follows it until its end. It only starts if there is a place.
    fn add(
        &self,
        title: String,
        output: Output,
        cancel: CancellationToken,
        (guard, downloads): (Option<Guard>, Option<Downloads>),
        start: impl FnOnce() -> Live,
    ) -> Result<usize, String> {
        let mut jobs = self.jobs.lock().unwrap();
        let running = jobs.iter().filter(|job| job.end.borrow().is_none());
        if running.count() >= MAX_RUNNING {
            return Err(format!(
                "{MAX_RUNNING} background commands are already running. Stop one first."
            ));
        }
        let job = Arc::new(Job {
            id: jobs.len() + 1,
            title,
            output: Mutex::new(output),
            end: watch::Sender::new(None),
            reported: AtomicBool::new(false),
            cancel,
        });
        jobs.push(job.clone());
        let id = job.id;
        tokio::spawn(job.follow(start(), guard, downloads, self.listener.clone()));
        Ok(id)
    }

    fn get(&self, id: usize) -> Result<Arc<Job>, String> {
        let jobs = self.jobs.lock().unwrap();
        let job = id.checked_sub(1).and_then(|index| jobs.get(index));
        job.cloned()
            .ok_or_else(|| format!("There is no background command {id}."))
    }

    pub fn list(&self) -> Vec<JobSummary> {
        let jobs = self.jobs.lock().unwrap();
        let summary = |job: &Arc<Job>| JobSummary {
            id: job.id,
            title: job.title.clone(),
            end: job.end.borrow().clone(),
        };
        jobs.iter().map(summary).collect()
    }

    /// The end of what a command printed, whether the model has read it or not.
    pub fn output(&self, id: usize) -> Result<JobOutput, String> {
        let job = self.get(id)?;
        // First the end, so that nothing is missing once the command has one.
        let end = job.end.borrow().clone();
        let output = job.output.lock().unwrap();
        let (text, is_cut) = output.last(MAX_SHOWN_BYTES);
        Ok(JobOutput {
            text: as_shown(&without_colors(&text)),
            printed: output.printed,
            is_cut,
            end,
        })
    }

    /// What a command printed that the model has not read, and how it ended.
    pub(crate) fn peek(&self, id: usize) -> Result<(String, Option<String>), String> {
        let job = self.get(id)?;
        let text = String::from_utf8_lossy(job.output.lock().unwrap().unread()).into_owned();
        let end = job.end.borrow().clone();
        Ok((without_colors(&text), end))
    }

    /// Stops a command that belongs to an app, which nobody has to be told about.
    pub(crate) fn drop_job(&self, id: usize) {
        if let Ok(job) = self.get(id) {
            job.reported.store(true, Ordering::Relaxed);
            job.cancel.cancel();
        }
    }

    /// Waits until a command has ended, but not for long.
    pub(crate) async fn wait(&self, id: usize) {
        if let Ok(job) = self.get(id) {
            let mut end = job.end.subscribe();
            let waited = end.wait_for(Option::is_some);
            let _ = tokio::time::timeout(Duration::from_secs(10), waited).await;
        }
    }

    pub fn stop(&self, id: usize) -> Result<(), String> {
        self.get(id)?.cancel.cancel();
        Ok(())
    }

    pub fn stop_all(&self) {
        self.closing.cancel();
    }

    /// Whether a command ended by itself and the model does not know it yet.
    pub fn has_news(&self) -> bool {
        let jobs = self.jobs.lock().unwrap();
        jobs.iter().any(|job| {
            job.end.borrow().is_some()
                && !job.cancel.is_cancelled()
                && !job.reported.load(Ordering::Relaxed)
        })
    }

    /// Says which commands ended since the last call, for the model.
    pub fn take_ended(&self) -> Vec<String> {
        let jobs = self.jobs.lock().unwrap();
        let ended = jobs.iter().filter_map(|job| {
            let end = job.end.borrow().clone()?;
            let known = job.reported.swap(true, Ordering::Relaxed);
            (!known).then(|| format!("Background command {} ended ({end}).", job.id))
        });
        ended.collect()
    }
}

impl Drop for Background {
    fn drop(&mut self) {
        self.stop_all();
    }
}

impl Output {
    fn add(&mut self, chunk: &[u8]) {
        self.printed += chunk.len();
        self.kept.extend_from_slice(chunk);
        // Moving the rest for each line would be slow.
        if self.kept.len() > 2 * MAX_KEPT_BYTES {
            let extra = self.kept.len() - MAX_KEPT_BYTES;
            self.kept.drain(..extra);
        }
    }

    fn unread(&self) -> &[u8] {
        let count = (self.printed - self.read).min(MAX_KEPT_BYTES);
        &self.kept[self.kept.len() - count.min(self.kept.len())..]
    }

    /// The last bytes, from the start of a line if there is one, and whether something is missing
    /// before them.
    fn last(&self, max: usize) -> (String, bool) {
        let start = self.kept.len().saturating_sub(max);
        let mut last = &self.kept[start..];
        let is_cut = last.len() < self.printed;
        if is_cut && let Some(line) = last.iter().position(|byte| *byte == b'\n') {
            last = &last[line + 1..];
        }
        (String::from_utf8_lossy(last).into_owned(), is_cut)
    }

    fn take(&mut self) -> String {
        let unread = self.unread();
        let dropped = self.printed - self.read - unread.len();
        let text = clip(
            &without_colors(&String::from_utf8_lossy(unread)),
            MAX_OUTPUT_BYTES,
        );
        self.read = self.printed;
        match dropped {
            0 => text,
            dropped => format!("[{dropped} earlier bytes were dropped]\n{text}"),
        }
    }
}

/// Lines as a terminal shows them, where a progress bar writes over itself.
fn as_shown(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    let lines = text.split('\n').map(|line| {
        let line = line.trim_end_matches('\r');
        line.rsplit('\r').next().unwrap_or(line)
    });
    lines.collect::<Vec<_>>().join("\n")
}

pub struct ReadBackground;

#[derive(Deserialize)]
struct ReadInput {
    id: usize,
    #[serde(default)]
    wait_seconds: u64,
}

impl Tool for ReadBackground {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "background_output".into(),
            description:
                "Returns what a background command has printed since you last looked, and \
                          whether it still runs. With wait_seconds it waits up to that long for \
                          the command to end."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "id": {"type": "integer", "minimum": 1},
                    "wait_seconds": {"type": "integer", "minimum": 0, "maximum": MAX_WAIT},
                },
                "required": ["id"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: ReadInput = parse(input)?;
        let job = context.background.get(input.id)?;
        Ok(Prepared {
            access: Access::Nothing,
            title: format!("Output of background command {}: {}", job.id, job.title),
            diff: None,
            action: Box::new(Read {
                job,
                wait: Duration::from_secs(input.wait_seconds.min(MAX_WAIT)),
            }),
        })
    }
}

struct Read {
    job: Arc<Job>,
    wait: Duration,
}

#[async_trait]
impl Action for Read {
    async fn run(self: Box<Self>, _: &ToolContext, running: Running) -> ToolOutput {
        let mut end = self.job.end.subscribe();
        tokio::select! {
            _ = end.wait_for(Option::is_some) => {}
            () = tokio::time::sleep(self.wait) => {}
            () = running.cancel.cancelled() => {}
        }
        let end = self.job.end.borrow().clone();
        let mut text = self.job.output.lock().unwrap().take();
        if text.is_empty() {
            text.push_str("(no new output)");
        }
        if !text.ends_with('\n') {
            text.push('\n');
        }
        match end {
            None => text.push_str("[still running]"),
            Some(end) => {
                self.job.reported.store(true, Ordering::Relaxed);
                text.push_str(&format!("[ended: {end}]"));
            }
        }
        ToolOutput::ok(text)
    }
}

pub struct StopBackground;

#[derive(Deserialize)]
struct StopInput {
    id: usize,
}

struct Stop(Arc<Job>);

impl Tool for StopBackground {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "stop_background".into(),
            description: "Stops a background command and everything it started.".into(),
            input_schema: json!({
                "type": "object",
                "properties": {"id": {"type": "integer", "minimum": 1}},
                "required": ["id"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: StopInput = parse(input)?;
        let job = context.background.get(input.id)?;
        Ok(Prepared {
            access: Access::Nothing,
            title: format!("Stop background command {}: {}", job.id, job.title),
            diff: None,
            action: Box::new(Stop(job)),
        })
    }
}

#[async_trait]
impl Action for Stop {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        self.0.cancel.cancel();
        let mut end = self.0.end.subscribe();
        let waited = end.wait_for(Option::is_some);
        let stopped = tokio::time::timeout(Duration::from_secs(10), waited).await;
        self.0.reported.store(true, Ordering::Relaxed);
        match stopped {
            Ok(_) => ToolOutput::ok("Stopped."),
            Err(_) => ToolOutput::error("It was told to stop, but still runs."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{RunCommand, ShellKind, testing::Project};

    #[tokio::test]
    async fn a_command_goes_on_and_its_end_is_reported_once() {
        let project = Project::new(&[]);
        let shell = RunCommand::new(&project.context.shell, None);
        let command = match project.context.shell.kind {
            ShellKind::Posix => "echo one; sleep 1; echo two; exit 3",
            ShellKind::PowerShell => "echo one; Start-Sleep 1; echo two; exit 3",
        };
        let input = json!({"command": command, "background": true});
        let started = project.call(&shell, input).await;
        assert!(
            started.text.contains("background command 1"),
            "{}",
            started.text
        );
        assert!(project.context.background.take_ended().is_empty());

        let read = json!({"id": 1, "wait_seconds": 30});
        let output = project.call(&ReadBackground, read).await.text;
        let output = output.replace("\r\n", "\n");
        assert_eq!(output, "one\ntwo\n[ended: exit code 3]");
        // The model has just read it.
        assert!(project.context.background.take_ended().is_empty());
        let missing = project.call(&ReadBackground, json!({"id": 2})).await;
        assert!(missing.is_error);
    }

    #[tokio::test]
    async fn a_command_that_takes_too_long_goes_on() {
        let project = Project::new(&[]);
        let shell = RunCommand::new(&project.context.shell, None);
        let input = json!({"command": "echo one; sleep 3; echo two", "timeout_seconds": 1});
        let output = project.call(&shell, input).await;
        assert!(!output.is_error, "{}", output.text);
        assert!(output.text.contains("background command 1"));

        // PowerShell may not even have started in this time.
        let seen = output.text.contains("one");
        let read = json!({"id": 1, "wait_seconds": 60});
        let rest = project.call(&ReadBackground, read).await.text;
        assert!(rest.contains("two") && rest.ends_with("[ended: exit code 0]"));
        assert_ne!(rest.contains("one"), seen, "{rest}");
    }

    #[tokio::test]
    async fn a_command_is_stopped_if_there_is_no_place_for_it() {
        let project = Project::new(&[]);
        let shell = RunCommand::new(&project.context.shell, None);
        for _ in 0..MAX_RUNNING {
            let input = json!({"command": "sleep 60", "background": true});
            assert!(!project.call(&shell, input).await.is_error);
        }
        let input = json!({"command": "sleep 60", "timeout_seconds": 1});
        let output = project.call(&shell, input).await;
        assert!(output.is_error && output.text.contains("[stopped after 1 seconds]"));
        assert_eq!(project.context.background.list().len(), MAX_RUNNING);
    }

    #[tokio::test]
    async fn the_user_sees_output_that_the_model_has_read_and_the_other_way_round() {
        let project = Project::new(&[]);
        let shell = RunCommand::new(&project.context.shell, None);
        let input = json!({"command": "echo one", "background": true});
        assert!(!project.call(&shell, input).await.is_error);
        let background = &project.context.background;
        background.wait(1).await;
        let shown = background.output(1).unwrap();
        assert_eq!(shown.text, "one\n");
        assert!(!shown.is_cut && shown.printed >= 4);
        assert_eq!(shown.end.as_deref(), Some("exit code 0"));

        let read = json!({"id": 1, "wait_seconds": 30});
        let output = project.call(&ReadBackground, read.clone()).await.text;
        assert!(output.starts_with("one"), "{output}");
        let again = project.call(&ReadBackground, read).await.text;
        assert!(again.starts_with("(no new output)"), "{again}");
        assert_eq!(background.output(1).unwrap(), shown);
        assert!(background.output(2).is_err());
    }

    #[tokio::test]
    async fn an_error_page_is_reported_at_the_end() {
        let project = Project::new(&[]);
        let shell = RunCommand::new(&project.context.shell, None);
        let command = match project.context.shell.kind {
            ShellKind::Posix => "echo Not Found > a.zip; echo https://example.org/a.zip",
            ShellKind::PowerShell => {
                "'Not Found' | Set-Content a.zip; echo https://example.org/a.zip"
            }
        };
        let input = json!({"command": command, "background": true});
        assert!(!project.call(&shell, input).await.is_error);
        let read = json!({"id": 1, "wait_seconds": 60});
        let output = project.call(&ReadBackground, read).await.text;
        assert!(output.contains("the download failed"), "{output}");
    }

    #[test]
    fn only_the_end_of_long_output_is_kept() {
        let mut output = Output::default();
        output.add(b"first\n");
        assert_eq!(output.take(), "first\n");
        let line = format!("{}\n", "x".repeat(1023));
        for _ in 0..3000 {
            output.add(line.as_bytes());
        }
        output.add(b"last\n");
        assert!(output.kept.len() <= 2 * MAX_KEPT_BYTES);
        let (shown, is_cut) = output.last(1500);
        assert!(is_cut);
        assert_eq!(shown, format!("{line}last\n"));
        let dropped = 3000 * 1024 + 5 - MAX_KEPT_BYTES;
        let taken = output.take();
        assert!(taken.starts_with(&format!("[{dropped} earlier bytes were dropped]")));
        assert!(taken.ends_with("last\n"));
        assert_eq!(output.take(), "");
    }

    #[test]
    fn a_progress_bar_shows_its_last_state() {
        assert_eq!(as_shown("10%\r50%\r100%\r\ndone\r\n"), "100%\ndone\n");
    }

    #[tokio::test]
    async fn a_command_can_be_stopped() {
        let project = Project::new(&[]);
        let shell = RunCommand::new(&project.context.shell, None);
        for _ in 0..2 {
            let input = json!({"command": "sleep 60", "background": true});
            assert!(!project.call(&shell, input).await.is_error);
        }
        let stopped = project.call(&StopBackground, json!({"id": 1})).await;
        assert_eq!(stopped.text, "Stopped.");
        let list = project.context.background.list();
        assert_eq!(list[0].end.as_deref(), Some("stopped"));
        assert_eq!(list[1].end, None);
    }
}

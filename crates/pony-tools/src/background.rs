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
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse,
    process::{self, End},
    shell::without_colors,
};

/// Only the end of longer output is kept.
const MAX_KEPT_BYTES: usize = 1024 * 1024;
const MAX_OUTPUT_BYTES: usize = 20_000;
const MAX_WAIT: u64 = 600;
const MAX_RUNNING: usize = 16;
/// Longer than any session.
const NO_LIMIT: Duration = Duration::from_secs(365 * 24 * 60 * 60);

type Listener = Box<dyn Fn(String) + Send + Sync>;

/// The background commands of a session. They end with it.
#[derive(Default)]
pub struct Background {
    jobs: Mutex<Vec<Arc<Job>>>,
    closing: CancellationToken,
    listener: Arc<OnceLock<Listener>>,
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
    /// What the model has not read yet.
    unread: Vec<u8>,
    dropped: usize,
}

/// One line of a list of background commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JobSummary {
    pub id: usize,
    pub title: String,
    /// `None` while the command runs.
    pub end: Option<String>,
}

impl Background {
    /// Calls `listener` with a message whenever a command ends by itself.
    pub fn on_end(&self, listener: impl Fn(String) + Send + Sync + 'static) {
        let _ = self.listener.set(Box::new(listener));
    }

    pub(crate) fn start(
        &self,
        command: Command,
        title: String,
        guard: Option<Guard>,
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
            output: Mutex::default(),
            end: watch::Sender::new(None),
            reported: AtomicBool::new(false),
            cancel: self.closing.child_token(),
        });
        jobs.push(job.clone());
        let id = job.id;
        let listener = self.listener.clone();
        tokio::spawn(async move {
            let _guard = guard;
            let add = |chunk: &[u8]| job.output.lock().unwrap().add(chunk);
            let end = match process::run(command, NO_LIMIT, &job.cancel, add).await {
                Ok(End::Exited(status)) => match status.code() {
                    Some(code) => format!("exit code {code}"),
                    None => status.to_string(),
                },
                Ok(End::TimedOut | End::Cancelled) => "stopped".into(),
                Err(error) => format!("could not run: {error}"),
            };
            if !job.cancel.is_cancelled()
                && let Some(listener) = listener.get()
            {
                listener(format!(
                    "Background command {id} ended ({end}): {}",
                    job.title
                ));
            }
            job.end.send_replace(Some(end));
        });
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

    /// What a command printed that the model has not read, and how it ended.
    pub(crate) fn peek(&self, id: usize) -> Result<(String, Option<String>), String> {
        let job = self.get(id)?;
        let text = String::from_utf8_lossy(&job.output.lock().unwrap().unread).into_owned();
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
        self.unread.extend_from_slice(chunk);
        let extra = self.unread.len().saturating_sub(MAX_KEPT_BYTES);
        self.unread.drain(..extra);
        self.dropped += extra;
    }

    fn take(&mut self) -> String {
        let taken = std::mem::take(self);
        let text = clip(
            &without_colors(&String::from_utf8_lossy(&taken.unread)),
            MAX_OUTPUT_BYTES,
        );
        match taken.dropped {
            0 => text,
            dropped => format!("[{dropped} earlier bytes were dropped]\n{text}"),
        }
    }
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

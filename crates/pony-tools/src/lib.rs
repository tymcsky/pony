//! The tools the agent works with.
//!
//! A call has two steps. [`Tool::prepare`] checks the input and says what the call would do, without
//! doing it. The engine then asks its permission gate, and only an allowed call reaches
//! [`Prepared::run`].

mod again;
mod app;
mod aside;
mod ask;
mod background;
mod downloads;
mod edit;
mod errors_in;
pub mod escapes;
pub mod examples;
mod failing;
mod foreground;
mod former_run;
mod github;
mod hang;
mod imports;
mod input;
mod kept;
mod missing;
mod named;
mod named_lines;
pub mod names;
mod outcome;
mod overview;
mod passages;
pub mod paths;
mod pipes;
mod plan;
mod process;
mod read;
mod relocate;
mod rename;
mod repaired;
mod requote;
mod retyped;
mod review;
mod runner_lines;
mod screen;
mod script;
mod search;
mod shell;
mod sign_in;
mod steps;
mod syntax;
mod tasks;
mod web;
mod web_search;
mod word;

use std::{
    collections::{BTreeSet, HashMap, HashSet},
    ops::Range,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use async_trait::async_trait;
use pony_protocol::model::{ImageData, ToolSpec};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;
use tokio_util::sync::CancellationToken;

use app::Apps;
pub use app::NAMES as APP_TOOLS;
pub use aside::run_aside;
pub use background::{Background, JobOutput, JobSummary};
pub use failing::failing_tests;
pub use former_run::run_in_copy;
pub use input::parse;
pub use kept::{clip_and_keep, keep};
pub use named::{Named, named_files, shown, tiny_project};
pub use overview::overview;
pub use pony_apps::find_browser;
pub use pony_sandbox::{Keeps, Sandbox, check_host};
pub use read::Attached;
pub use script::{Finished, run_script};
pub use shell::{GOES_ON, RunCommand, Shell, ShellKind, TOOLS_VARIABLE, tools_variable};
pub use steps::follow as follow_steps;
pub use web_search::{SearchService, WebSearch};

/// What the tools of one session share.
pub struct ToolContext {
    /// The project folder, with symbolic links resolved.
    pub root: PathBuf,
    pub shell: Shell,
    /// Environment variables that commands must not see, such as API keys.
    pub hidden_env: Vec<String>,
    /// `None` if commands run without limits.
    pub sandbox: Option<Arc<Sandbox>>,
    /// The folder for downloaded tools, which stays when the session is closed.
    pub tools: Option<PathBuf>,
    pub background: Arc<Background>,
    /// What the model has opened to look at.
    apps: Apps,
    /// Whether the model can see pictures.
    sees: AtomicBool,
    /// Whether somebody runs the changed code with other values, and tells the model what they change.
    tries_values: AtomicBool,
    /// How many bytes a result can have, if the model has little room.
    max_result: AtomicUsize,
    /// The content of each file when the model last saw it.
    seen: Mutex<HashMap<PathBuf, Vec<u8>>>,
    /// What the last change of a tool replaced in each file.
    replaced: Mutex<HashMap<PathBuf, edit::Replaced>>,
    /// The files that were not there before a tool wrote them.
    made: Mutex<HashSet<PathBuf>>,
    /// The files in which the last change of a tool left a mistake.
    broken: Mutex<HashSet<PathBuf>>,
    /// The names that a change took out of the file that defined them, while others still used them.
    gone: Mutex<BTreeSet<String>>,
    /// What each file defined before the changes of the model.
    former: Mutex<HashMap<PathBuf, edit::Former>>,
    /// What the last command that failed in code of the project printed, until a tool changes a file.
    failure: Mutex<Option<String>>,
}

impl ToolContext {
    /// The path of a file that the model names, with its links resolved. In the sandbox `/tmp` can be a folder of
    /// this session, and the file is then in there, unless there is one with this name outside.
    pub(crate) fn resolve(&self, name: &str) -> Result<PathBuf, String> {
        let path = paths::resolve(&self.root, name)?;
        if path.starts_with(&self.root) || path.exists() {
            return Ok(path);
        }
        let behind = self.sandbox.as_ref().and_then(|sandbox| {
            // In another folder that is there, the file is meant for that one.
            let folder = path.ancestors().skip(1).find(|folder| folder.exists())?;
            let is_temp = sandbox.behind(folder)? == sandbox.temp();
            sandbox.behind(&path).filter(|_| is_temp)
        });
        match behind {
            // A command could have made a link there that leads out.
            Some(behind) => paths::resolve(&self.root, &behind.to_string_lossy()),
            None => Ok(path),
        }
    }

    /// A folder for files that Pony shares with a command, until it is dropped.
    pub fn shared_folder(&self, prefix: &str) -> std::io::Result<tempfile::TempDir> {
        let mut folder = tempfile::Builder::new();
        folder.prefix(prefix);
        match &self.sandbox {
            // Commands in the sandbox can write only in their own one.
            Some(sandbox) => folder.tempdir_in(sandbox.temp()),
            None => folder.tempdir(),
        }
    }

    pub fn new(root: PathBuf, shell: Shell, hidden_env: Vec<String>) -> Self {
        ToolContext {
            root,
            shell,
            hidden_env,
            sandbox: None,
            tools: None,
            background: Arc::default(),
            apps: Apps::default(),
            sees: AtomicBool::new(false),
            tries_values: AtomicBool::new(false),
            max_result: AtomicUsize::new(usize::MAX),
            seen: Mutex::default(),
            replaced: Mutex::default(),
            made: Mutex::default(),
            broken: Mutex::default(),
            gone: Mutex::default(),
            former: Mutex::default(),
            failure: Mutex::default(),
        }
    }

    pub fn with_sandbox(mut self, sandbox: Option<Arc<Sandbox>>) -> Self {
        self.sandbox = sandbox;
        self
    }

    pub fn with_tools(mut self, tools: Option<PathBuf>) -> Self {
        self.tools = tools;
        self
    }

    /// Sets how many bytes a result can have. Tools that return long text in parts then make smaller
    /// ones, so that nothing is missing from their middle.
    pub fn limit_results(&self, bytes: usize) {
        self.max_result.store(bytes, Ordering::Relaxed);
    }

    /// The most that a tool returns whose own limit is `bytes`.
    pub fn result_limit(&self, bytes: usize) -> usize {
        self.max_result.load(Ordering::Relaxed).min(bytes)
    }

    /// Says whether the model can see pictures. Without that, apps are only described in text.
    pub fn show_images(&self, sees: bool) {
        self.sees.store(sees, Ordering::Relaxed);
    }

    /// Says whether the engine runs the changed code with other values. Edits then need not guess what these change.
    pub fn values_are_tried(&self, tried: bool) {
        self.tries_values.store(tried, Ordering::Relaxed);
    }

    fn tries_values(&self) -> bool {
        self.tries_values.load(Ordering::Relaxed)
    }

    /// The model has finished its work, so the person may use what it left open.
    pub async fn leave_apps_open(&self) {
        self.apps.leave_to_person().await;
    }

    fn mark_seen(&self, path: &Path, bytes: Vec<u8>) {
        // Somebody else has worked on it, so it is no longer only the model's.
        if self.was_seen(path, &bytes) == Some(false) {
            self.made.lock().unwrap().remove(path);
        }
        self.seen.lock().unwrap().insert(path.into(), bytes);
    }

    /// Whether the model changed a file, and nobody else did after that. `bytes` are in it now.
    fn has_own_change(&self, path: &Path, bytes: &[u8]) -> bool {
        let is_changed = self.replaced.lock().unwrap().contains_key(path)
            || self.made.lock().unwrap().contains(path);
        is_changed && self.was_seen(path, bytes) == Some(true)
    }

    /// Notes what a tool wrote. `is_new` says that there was no such file before.
    fn mark_written(&self, path: &Path, bytes: Vec<u8>, is_new: bool) {
        if self.seen.lock().unwrap().get(path) != Some(&bytes) {
            *self.failure.lock().unwrap() = None;
        }
        if is_new {
            self.made.lock().unwrap().insert(path.into());
        }
        let before = self.seen.lock().unwrap().insert(path.into(), bytes);
        if let Some(before) = before {
            let replaced = edit::Replaced::new(before);
            self.replaced.lock().unwrap().insert(path.into(), replaced);
        }
    }

    /// The mistakes that the model has left in files, if any, for the model.
    pub fn mistakes(&self) -> Option<String> {
        edit::mistakes::all_open(self)
    }

    /// Code that the model copied into a new file, and that is still in the old one.
    pub fn copies(&self) -> Option<String> {
        edit::copied::left(self)
    }

    /// The files that are still as the model last saw them.
    fn unchanged_files(&self) -> Vec<PathBuf> {
        let seen = self.seen.lock().unwrap();
        let same = |(path, bytes): &(&PathBuf, &Vec<u8>)| is_same(path, bytes);
        let mut files: Vec<_> = seen.iter().filter(same).map(|(p, _)| p.clone()).collect();
        files.sort();
        files
    }

    /// The files that the model made itself in this session, and that nobody else has changed since.
    pub fn own_files(&self) -> Vec<PathBuf> {
        let made = self.made.lock().unwrap();
        let mut files = self.unchanged_files();
        files.retain(|path| made.contains(path));
        files
    }

    /// Which of these files a command changed, with the lines that are new, for the model. They count
    /// as seen from then on, so its next edit is not refused for its own change.
    fn report_changes(&self, files: &[PathBuf]) -> Option<String> {
        let mut seen = self.seen.lock().unwrap();
        let mut report = String::new();
        let mut others = Vec::new();
        for path in files {
            let Some(before) = seen.get(path).filter(|bytes| !is_same(path, bytes)) else {
                continue;
            };
            let name = paths::display(&self.root, path);
            let Ok(after) = std::fs::read(path) else {
                seen.remove(path);
                continue;
            };
            if report.len() < MAX_REPORT {
                let lines = edit::changed_lines(before, &after);
                report.push_str(&format!(
                    "\n[The command changed {name}. This is how it looks now:]\n{lines}"
                ));
            } else {
                others.push(name);
            }
            seen.insert(path.clone(), after);
        }
        if !others.is_empty() {
            report.push_str(&format!("\n[It also changed {}]\n", others.join(", ")));
        }
        (!report.is_empty()).then_some(report)
    }

    /// The only file that the model knows with this text in it.
    fn only_file_with(&self, text: &str) -> Option<PathBuf> {
        let seen = self.seen.lock().unwrap();
        let has_it = |bytes: &[u8]| {
            let whole = String::from_utf8_lossy(bytes).replace("\r\n", "\n");
            whole.contains(&text.replace("\r\n", "\n"))
        };
        let mut found = seen.iter().filter(|(_, bytes)| has_it(bytes));
        let (path, _) = found.next()?;
        found.next().is_none().then(|| path.clone())
    }

    fn was_seen(&self, path: &Path, bytes: &[u8]) -> Option<bool> {
        self.seen
            .lock()
            .unwrap()
            .get(path)
            .map(|seen| seen == bytes)
    }
}

/// How many bytes about changed files a command adds to its result, more or less.
const MAX_REPORT: usize = 2_000;

fn is_same(path: &Path, bytes: &[u8]) -> bool {
    // Most files that changed have another size, which is quicker to find out.
    let same_size = std::fs::metadata(path).is_ok_and(|meta| meta.len() == bytes.len() as u64);
    same_size && std::fs::read(path).is_ok_and(|now| now == bytes)
}

/// What a call touches. The permission gate decides on this alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Access {
    /// Reads a file or folder. The path is absolute and has its links resolved.
    Read(PathBuf),
    /// Creates or changes a file.
    Write(PathBuf),
    /// Changes several files.
    WriteAll(Vec<PathBuf>),
    /// Runs a command. In the sandbox, or without one, as the context says.
    Shell(String),
    /// Runs a command outside the sandbox, where it can do anything the user can.
    Unsandboxed(String),
    /// Loads something from this site.
    Fetch(String),
    /// Calls a tool of an MCP server.
    Mcp { server: String, tool: String },
    /// Changes the notes for later sessions.
    Remember,
    /// Touches nothing that needs a permission.
    Nothing,
    /// Asks the user to agree to a plan, which ends plan mode.
    Plan(String),
    /// Asks the user something. Each choice has a label and an explanation, which can be empty.
    Question {
        question: String,
        choices: Vec<(String, String)>,
    },
}

#[derive(Clone, Debug, Default)]
pub struct ToolOutput {
    pub text: String,
    pub image: Option<ImageData>,
    pub is_error: bool,
}

impl ToolOutput {
    pub fn ok(text: impl Into<String>) -> Self {
        ToolOutput {
            text: text.into(),
            ..Self::default()
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        ToolOutput {
            text: text.into(),
            image: None,
            is_error: true,
        }
    }
}

/// What a running call can use to report and to notice that it should stop.
#[derive(Clone)]
pub struct Running {
    pub cancel: CancellationToken,
    pub output: UnboundedSender<String>,
}

#[async_trait]
pub trait Action: Send + Sync {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput;
}

/// A checked call that has not run yet.
pub struct Prepared {
    pub access: Access,
    /// One line for the user.
    pub title: String,
    /// The change to a file, as a unified diff.
    pub diff: Option<String>,
    action: Box<dyn Action>,
}

impl Prepared {
    /// A call without a diff.
    pub fn new(access: Access, title: String, action: impl Action + 'static) -> Self {
        Prepared {
            access,
            title,
            diff: None,
            action: Box::new(action),
        }
    }

    pub async fn run(self, context: &ToolContext, running: Running) -> ToolOutput {
        self.action.run(context, running).await
    }
}

pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;

    /// Whether calls can run at the same time as other calls.
    fn is_read_only(&self) -> bool {
        false
    }

    /// Checks a call. The error is a message for the model.
    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String>;
}

/// The tools that change files and nothing else.
pub const CHANGING_FILES: [&str; 4] = ["edit_file", "write_file", "rename", "move_code"];

pub fn builtin(shell: &Shell, sandbox: Option<&Sandbox>) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(read::ReadFile),
        Arc::new(search::Glob),
        Arc::new(search::Grep),
        Arc::new(edit::EditFile),
        Arc::new(edit::WriteFile),
        Arc::new(rename::Rename),
        Arc::new(relocate::MoveCode),
        Arc::new(shell::RunCommand::new(shell, sandbox)),
        Arc::new(background::ReadBackground),
        Arc::new(background::StopBackground),
        Arc::new(app::OpenApp::new(sandbox)),
        Arc::new(app::UseApp),
        Arc::new(web::WebFetch),
        Arc::new(tasks::UpdateTasks),
        Arc::new(review::ReportFindings),
        Arc::new(plan::PresentPlan),
        Arc::new(ask::AskUser),
    ]
}

/// Shortens text that is too long, keeping its start and its end.
pub fn clip(text: &str, max: usize) -> String {
    clip_with(text, max, "")
}

/// What is left out of a text that is too long. The end of an output says more than its start.
fn middle(text: &str, max: usize) -> Range<usize> {
    let mut head = max / 3;
    while !text.is_char_boundary(head) {
        head -= 1;
    }
    let mut tail = text.len() - (max - max / 3);
    while !text.is_char_boundary(tail) {
        tail += 1;
    }
    head..tail
}

/// The same with a remark at the place where something is missing.
fn clip_with(text: &str, max: usize, remark: &str) -> String {
    if text.len() <= max {
        return text.into();
    }
    let Range {
        start: head,
        end: tail,
    } = middle(text, max);
    let left_out = tail - head;
    format!(
        "{}\n\n[{left_out} bytes left out{remark}]\n\n{}",
        &text[..head],
        &text[tail..]
    )
}

#[cfg(test)]
mod testing {
    use super::*;

    pub struct Project {
        pub dir: tempfile::TempDir,
        pub context: ToolContext,
    }

    impl Project {
        pub fn new(files: &[(&str, &str)]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            for (path, text) in files {
                let path = dir.path().join(path);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, text).unwrap();
            }
            let root = paths::canonical(dir.path()).unwrap();
            let context = ToolContext::new(root, Shell::detect(), vec!["POISON".into()]);
            Project { dir, context }
        }

        pub fn text(&self, path: &str) -> String {
            std::fs::read_to_string(self.dir.path().join(path)).unwrap()
        }

        pub async fn call(&self, tool: &dyn Tool, input: Value) -> ToolOutput {
            let (output, _receiver) = tokio::sync::mpsc::unbounded_channel();
            let running = Running {
                cancel: CancellationToken::new(),
                output,
            };
            match tool.prepare(input, &self.context) {
                Ok(prepared) => prepared.run(&self.context, running).await,
                Err(message) => ToolOutput::error(message),
            }
        }
    }

    #[tokio::test]
    #[cfg(target_os = "linux")]
    async fn commands_and_tools_mean_the_same_temporary_folder() {
        let mut project = Project::new(&[]);
        let sandbox = Sandbox::new(pony_sandbox::Options {
            root: project.context.root.clone(),
            home: project.context.root.join("home"),
            ..Default::default()
        });
        // Not every computer has one.
        let Ok(sandbox) = sandbox else { return };
        let temp = sandbox.temp().to_owned();
        let shell = RunCommand::new(&project.context.shell, Some(&sandbox));
        project.context.sandbox = Some(Arc::new(sandbox));
        let name = format!("/tmp/try-{}.txt", std::process::id());
        let input = serde_json::json!({"path": name, "content": "from the tool"});
        let written = project.call(&edit::WriteFile, input).await;
        assert!(!written.is_error, "{}", written.text);
        assert!(!Path::new(&name).exists());
        let input = serde_json::json!({"command": format!("cat {name}")});
        let output = project.call(&shell, input).await;
        assert!(output.text.contains("from the tool"), "{}", output.text);

        // What is there outside is what the person means.
        let outside = tempfile::Builder::new().tempdir_in("/tmp").unwrap();
        let new = outside.path().join("new.txt");
        assert_eq!(project.context.resolve(new.to_str().unwrap()), Ok(new));
        // A link must not lead out without a check of where it goes.
        std::os::unix::fs::symlink(outside.path(), temp.join("link")).unwrap();
        let linked = project.context.resolve("/tmp/link/new.txt");
        assert_eq!(linked, Ok(outside.path().join("new.txt")));
    }

    #[test]
    fn clipping_keeps_both_ends() {
        let text = format!("start{}end", "é".repeat(1000));
        let clipped = clip(&text, 100);
        assert!(clipped.starts_with("start") && clipped.ends_with("end"));
        assert!(clipped.len() < 150);
        assert_eq!(clip("short", 100), "short");
    }
}

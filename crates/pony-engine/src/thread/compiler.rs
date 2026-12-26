//! Lets the compiler of the project check the code beside the work of the model. A change often breaks a file that
//! the model did not open, and it would otherwise find that out much later, or never.

mod command;
mod fault;

use std::{path::Path, time::Duration};

use futures_util::FutureExt;
use tokio::{task::JoinHandle, time::timeout};
use tokio_util::sync::{CancellationToken, DropGuard};

use self::fault::Fault;

pub use self::command::find;

/// How long the compiler has. The first time it may have to build all that the project uses.
pub const MAX_TIME: Duration = Duration::from_secs(10 * 60);
/// How long the model has to wait for it at the end.
const MAX_WAIT: Duration = Duration::from_secs(60);
/// How many errors the model gets at once. One mistake can cause many.
const MAX_SHOWN: usize = 6;

#[derive(Default)]
pub struct Compiler {
    /// A file that changed since the compiler began last.
    due: Option<String>,
    running: Option<Running>,
    /// The errors that it found last.
    left: Vec<Fault>,
    /// The errors that the model knows about.
    told: Vec<Fault>,
    /// Whether the model was sent back because of them for this request.
    asked: bool,
}

struct Running {
    /// The file that changed.
    file: String,
    task: JoinHandle<Option<Vec<Fault>>>,
    _stop: DropGuard,
}

impl Compiler {
    pub fn changed(&mut self, file: String) {
        // What it says about the code before the change is worth nothing now.
        self.running = None;
        self.due = Some(file);
    }

    /// Stops the compiler until later. A command of the model may need the same files, or correct an error.
    pub fn pause(&mut self) {
        self.collect();
        if let Some(running) = self.running.take() {
            self.due.get_or_insert(running.file);
        } else if let Some(fault) = self.left.first() {
            self.due.get_or_insert(fault.file.clone());
        }
    }

    pub fn due(&self) -> Option<&str> {
        self.due.as_deref()
    }

    /// There is no way to check this file.
    pub fn skip(&mut self) {
        self.due = None;
        self.left.clear();
    }

    /// Follows a compiler that runs, until `stop` is dropped.
    pub fn follow(
        &mut self,
        output: impl Future<Output = Option<String>> + Send + 'static,
        root: &Path,
        stop: CancellationToken,
    ) {
        let Some(file) = self.due.take() else {
            return;
        };
        let (root, changed) = (root.to_owned(), file.clone());
        let task = tokio::spawn(async move {
            let output = output.await?;
            Some(fault::all(&output, &root, &changed))
        });
        self.running = Some(Running {
            file,
            task,
            _stop: stop.drop_guard(),
        });
    }

    /// Takes over what the compiler found, if it is done.
    fn collect(&mut self) {
        if let Some(running) = self.running.take_if(|running| running.task.is_finished()) {
            self.found(running.task.now_or_never().and_then(Result::ok).flatten());
        }
    }

    /// Without a result, for example because the compiler took too long, nothing is known.
    fn found(&mut self, faults: Option<Vec<Fault>>) {
        self.left = faults.unwrap_or_default();
        let left = &self.left;
        self.told
            .retain(|told| left.iter().any(|fault| fault.is_same(told)));
    }

    pub fn is_running(&self) -> bool {
        self.running.is_some()
    }

    /// Waits for the compiler, but not for ever. It is stopped then.
    pub async fn wait(&mut self) {
        if let Some(mut running) = self.running.take() {
            let ended = timeout(MAX_WAIT, &mut running.task).await;
            self.found(ended.ok().and_then(Result::ok).flatten());
        }
    }

    /// What the model does not know yet, and how many errors that are.
    pub fn take_news(&mut self) -> Option<(usize, String)> {
        self.collect();
        let is_new = |fault: &&Fault| !self.told.iter().any(|told| told.is_same(fault));
        let new: Vec<_> = self.left.iter().filter(is_new).cloned().collect();
        if new.is_empty() {
            return None;
        }
        let text = format!(
            "Pony ran the compiler after your last change. It finds {}:\n\n{}\n\nIf your next step corrects this \
             anyway, go on with it. Otherwise correct it now. Leave what has nothing to do with your changes.",
            count(new.len()),
            shown(&new)
        );
        let found = new.len();
        self.told.extend(new);
        Some((found, text))
    }

    /// What to tell a model that wants to end and leaves errors.
    pub fn take_left(&mut self) -> Option<String> {
        if self.asked || self.left.is_empty() {
            return None;
        }
        self.asked = true;
        self.told.clone_from(&self.left);
        Some(format!(
            "The work is not done yet, because the compiler finds {}:\n\n{}\n\nIf your \
             changes are the reason, correct it now, and then answer the person again. If it was like this \
             before, only tell the person.",
            count(self.left.len()),
            shown(&self.left)
        ))
    }
}

fn count(faults: usize) -> String {
    match faults {
        1 => "an error".into(),
        faults => format!("{faults} errors"),
    }
}

fn shown(faults: &[Fault]) -> String {
    let first = faults.iter().take(MAX_SHOWN).map(Fault::in_words);
    let mut text = first.collect::<Vec<_>>().join("\n");
    if faults.len() > MAX_SHOWN {
        text.push_str(&format!("\nand {} more", faults.len() - MAX_SHOWN));
    }
    text
}

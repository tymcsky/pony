//! Tells tests that failed before the request too from those that the work since then broke. A model that cannot
//! tell them apart looks for a mistake that it did not make, or blames its own on the project.

use std::{
    collections::{BTreeSet, HashMap},
    path::Path,
    time::Duration,
};

use pony_protocol::Event;
use pony_tools::{failing_tests, run_in_copy};
use tokio_util::sync::CancellationToken;

use super::{
    super::steer::{
        Done,
        tests_run::{changed_code, only_tests},
    },
    Worker,
};

/// The person may wait for this, so it is only for quick tests.
const MAX_TIME: Duration = Duration::from_secs(60);
/// A project that takes longer to copy is too large for this.
const MAX_COPY_TIME: Duration = Duration::from_secs(15);
/// How many tests are named at most.
const MAX_NAMES: usize = 10;

type Names = BTreeSet<String>;

/// What failed since the request, and before it.
#[derive(Default)]
pub struct Before {
    /// The code that changed last since the request.
    changed: Option<String>,
    /// The tests that failed last, and the command that ran them.
    failed: Option<(String, Names)>,
    /// What failed before the request, for each command. `None` if that is not known, or no news for the model.
    known: HashMap<String, Option<Names>>,
}

impl Before {
    /// Follows a call that ran or failed.
    pub fn follow(&mut self, call: &Done) {
        if let Some(path) = changed_code(call) {
            self.changed = Some(path);
        }
        let command = call.input["command"].as_str().unwrap_or_default().trim();
        if call.name != "shell" || !only_tests(command) {
            return;
        }
        self.failed = None;
        if !call.failed {
            return;
        }
        match &self.changed {
            // The model has seen itself what failed before its work.
            None => _ = self.known.insert(command.to_owned(), None),
            Some(path) if needs_no_build(path) => {
                self.failed = Some((command.to_owned(), failing_tests(call.text)));
            }
            Some(_) => {}
        }
    }
}

impl Worker {
    /// Says which of the tests that just failed did so before the request too. For that, they run on a copy of
    /// the files from then.
    pub(super) async fn compare_with_before(
        &mut self,
        cancel: &CancellationToken,
    ) -> Option<String> {
        let (command, now) = self.before.failed.take()?;
        if now.is_empty() || !self.config.finish_check || !self.can_test() {
            return None;
        }
        if !self.before.known.contains_key(&command) {
            let before = self.failed_before(&command, cancel).await;
            self.before.known.insert(command.clone(), before);
        }
        compared(self.before.known[&command].as_ref()?, &now)
    }

    async fn failed_before(&self, command: &str, cancel: &CancellationToken) -> Option<Names> {
        let checkpoints = self.config.checkpoints.as_ref()?;
        let files = self.files_before()?;
        if !self.may_run_aside(command, cancel).await {
            return None;
        }
        let message = "Running the tests on the files from before the request".to_owned();
        self.shared.hub.emit(Event::Activity { message });
        let context = &self.config.context;
        let mut folder = tempfile::Builder::new();
        folder.prefix("before-");
        // Commands in the sandbox can write only in their own one.
        let folder = match &context.sandbox {
            Some(sandbox) => folder.tempdir_in(sandbox.temp()),
            None => folder.tempdir(),
        };
        // Without a copy, the model only does not hear this.
        let folder = folder.ok()?;
        let copy = checkpoints.at(folder.path());
        let filled = tokio::time::timeout(MAX_COPY_TIME, copy.fill(files)).await;
        filled.ok()?.ok()?;
        let project = context.root.strip_prefix(checkpoints.top()).ok()?;
        let copy = folder.path().join(project);
        let ended = run_in_copy(context, &copy, command, MAX_TIME, cancel.child_token()).await?;
        let failing = failing_tests(&ended.output);
        // Otherwise something else went wrong.
        (ended.succeeded || !failing.is_empty()).then_some(failing)
    }
}

/// Tests of other languages would first compile the whole copy.
fn needs_no_build(path: &str) -> bool {
    let ending = Path::new(path).extension().unwrap_or_default();
    [
        "cjs", "cts", "go", "js", "jsx", "mjs", "mts", "php", "py", "rb", "ts", "tsx",
    ]
    .iter()
    .any(|known| ending == *known)
}

/// `None` if nothing is certain.
fn compared(before: &Names, now: &Names) -> Option<String> {
    // Either the work corrected some of them, or something is missing in the copy.
    if !before.is_subset(now) {
        return None;
    }
    let start = "Pony ran the same tests on the files as they were before the request.";
    let new: Vec<&String> = now.difference(before).collect();
    if before.is_empty() {
        return Some(format!(
            "{start} None of them failed there, so what fails now comes from what changed since."
        ));
    }
    let old = named(&before.iter().collect::<Vec<_>>());
    let old = format!("{start} These failed there too, so your changes are not the reason:\n{old}");
    if new.is_empty() {
        return Some(format!(
            "{old}\nLeave them as they are, unless the request is about them, and name them in your answer."
        ));
    }
    let new = named(&new);
    Some(format!("{old}\nThese did not, so correct them:\n{new}"))
}

fn named(tests: &[&String]) -> String {
    let mut lines: Vec<String> = tests
        .iter()
        .take(MAX_NAMES)
        .map(|name| format!("- {name}"))
        .collect();
    if tests.len() > MAX_NAMES {
        lines.push(format!("- and {} more", tests.len() - MAX_NAMES));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_is_certain_is_said() {
        let names = |names: &[&str]| -> Names { names.iter().map(|&name| name.into()).collect() };
        let none = compared(&names(&[]), &names(&["a"])).unwrap();
        assert!(none.contains("None of them failed there"), "{none}");
        let same = compared(&names(&["a"]), &names(&["a"])).unwrap();
        assert!(same.contains("reason:\n- a\nLeave them"), "{same}");
        let more = compared(&names(&["a"]), &names(&["a", "b"])).unwrap();
        assert!(
            more.contains("reason:\n- a\nThese did not, so correct them:\n- b"),
            "{more}"
        );
        assert_eq!(compared(&names(&["a", "c"]), &names(&["a"])), None);
    }
}

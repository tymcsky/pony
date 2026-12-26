//! Follows whether the model tries its changes while it works. A small model likes to write much code before
//! it runs any of it, and then cannot tell which change broke what. And when a check keeps failing, it
//! goes on with the same idea about the cause.

use std::collections::HashMap;

use pony_tools::clip;

use super::{circles::Done, shown::is_code};

/// After how many changes without a run the model is told to try them.
const MAX_CHANGES: u32 = 6;
/// After how many failures of one command, each with a new change before it, the model is told to look
/// for the cause in another way. It hears that again after as many more.
const MAX_FAILURES: u32 = 3;
const COMMAND_BYTES: usize = 200;

#[derive(Default)]
pub struct Checks {
    /// How many changes to code there were since something ran.
    changes: u32,
    /// How many there were in all.
    all_changes: u32,
    /// The commands that failed the last time that they ran.
    failing: HashMap<String, Failing>,
    note: Option<String>,
}

struct Failing {
    /// How often it failed with a new change before it.
    count: u32,
    /// How many changes there were before the last time.
    changes: u32,
}

impl Checks {
    /// Follows a call that ran or failed.
    pub fn follow(&mut self, call: &Done) {
        match call.name {
            "edit_file" | "write_file" if !call.failed => {
                if is_code(call.input["path"].as_str().unwrap_or_default()) {
                    self.change();
                }
            }
            // A name is nearly always one of the code.
            "rename" | "move_code" if !call.failed => self.change(),
            "shell" => self.ran(call),
            "open_app" | "use_app" => self.changes = 0,
            _ => {}
        }
    }

    fn change(&mut self) {
        self.changes += 1;
        self.all_changes += 1;
        if self.changes == MAX_CHANGES {
            self.note = Some(format!(
                "You made {MAX_CHANGES} changes and have not run anything since. A mistake is easier \
                 to find while there are few changes. Run what checks them quickly now, such as the \
                 build or the tests for this part. If parts are still missing, so that nothing can \
                 run, write those first and run it then."
            ));
        }
    }

    fn ran(&mut self, call: &Done) {
        self.changes = 0;
        // What it had to say about them is no longer true.
        self.note = None;
        let command = call.input["command"].as_str().unwrap_or_default().trim();
        if !call.failed {
            self.failing.remove(command);
            return;
        }
        let all_changes = self.all_changes;
        let failing = self.failing.entry(command.to_owned()).or_insert(Failing {
            count: 0,
            changes: 0,
        });
        // Without a change before it, it had to fail again. The first time counts anyway.
        if failing.count > 0 && failing.changes == all_changes {
            return;
        }
        (failing.count, failing.changes) = (failing.count + 1, all_changes);
        if failing.count.is_multiple_of(MAX_FAILURES) {
            self.note = Some(format!(
                "This command has failed {} times, although you changed something before each run:\n\
                 {}\nIf each change got it further, go on. If it is still the same problem, your idea \
                 of the cause is probably wrong, so do not change the code on a guess again. Read the \
                 first error once more, word by word. Name two other causes that would give exactly \
                 this error, and find out which one it is before the next change: print the values, or \
                 run the smallest piece that fails. Take back changes that did not help.",
                failing.count,
                clip(command, COMMAND_BYTES)
            ));
        }
    }

    /// What to tell the model after this reply.
    pub fn note(&mut self) -> Option<String> {
        self.note.take()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn follow(checks: &mut Checks, name: &str, input: &Value, failed: bool) -> Option<String> {
        checks.follow(&Done {
            name,
            input,
            text: "",
            image: None,
            failed,
        });
        checks.note()
    }

    fn edit(checks: &mut Checks, path: &str) -> Option<String> {
        follow(checks, "edit_file", &json!({ "path": path }), false)
    }

    fn run(checks: &mut Checks, command: &str, failed: bool) -> Option<String> {
        follow(checks, "shell", &json!({ "command": command }), failed)
    }

    #[test]
    fn many_changes_without_a_run_lead_to_one_note() {
        let mut checks = Checks::default();
        let edits = |checks: &mut Checks, count: u32| {
            let notes = (0..count).filter_map(|_| edit(checks, "src/a.rs"));
            notes.count()
        };
        assert_eq!(edits(&mut checks, MAX_CHANGES - 1), 0);
        run(&mut checks, "cargo test", false);
        assert_eq!(edits(&mut checks, MAX_CHANGES - 1), 0);
        assert_eq!(edits(&mut checks, 1), 1);
        assert_eq!(edits(&mut checks, 20), 0);
        // Text needs no run, and an edit that failed changed nothing.
        let mut checks = Checks::default();
        for _ in 0..20 {
            assert_eq!(edit(&mut checks, "README.md"), None);
            let input = json!({"path": "a.rs"});
            assert_eq!(follow(&mut checks, "edit_file", &input, true), None);
        }
    }

    #[test]
    fn a_check_that_keeps_failing_leads_to_a_note() {
        let mut checks = Checks::default();
        let attempt = |checks: &mut Checks, failed: bool| {
            edit(checks, "a.rs");
            run(checks, "cargo test", failed)
        };
        assert_eq!(attempt(&mut checks, true), None);
        assert_eq!(attempt(&mut checks, true), None);
        // Another command in between does not matter, and neither does a run without a change.
        assert_eq!(run(&mut checks, "cargo build", false), None);
        assert_eq!(run(&mut checks, "cargo test", true), None);
        let note = attempt(&mut checks, true).unwrap();
        assert!(note.contains("failed 3 times") && note.contains("cargo test"));
        assert_eq!(attempt(&mut checks, true), None);
        assert_eq!(attempt(&mut checks, true), None);
        assert!(attempt(&mut checks, true).unwrap().contains("6 times"));
        // Once it went well, the count begins again.
        attempt(&mut checks, false);
        assert_eq!(attempt(&mut checks, true), None);
        assert_eq!(attempt(&mut checks, true), None);
        assert!(attempt(&mut checks, true).is_some());
    }
}

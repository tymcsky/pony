//! Follows whether the model tries its changes while it works. A small model likes to write much code before
//! it runs any of it, and then cannot tell which change broke what. And when a check keeps failing, it
//! goes on with the same idea about the cause.

use std::collections::HashMap;

use pony_tools::clip;

use super::{
    circles::{Done, is_time},
    hash,
    shown::is_code,
};

/// After how many changes without a run the model is told to try them.
const MAX_CHANGES: u32 = 6;
/// After how many failures of one command, each with a new change before it, the model is told to look
/// for the cause in another way. It hears that again after as many more.
const MAX_FAILURES: u32 = 3;
/// After how many changes in a row that made no difference to a failure the model begins again.
const MAX_SAME: u32 = 5;
/// An output with fewer words, such as only the exit code, says nothing about the reason.
const MIN_WORDS: usize = 8;
const SAME: &str = "It fails in exactly the same way as before your last change. So that change did not touch the \
    reason, or the command does not use what you changed. Find out which of the two it is before you change more.";
const SAME_IN_NEW_CODE: &str = "It fails in exactly the same way as before your last change, and the steps show that \
    the new code ran. So that change did not touch the reason. Look for the first value in the steps that is not \
    what it should be, and correct the line that it comes from.";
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
    /// Whether the changes lead nowhere.
    pub is_stuck: bool,
    /// Whether the model began again in this turn. That helps once.
    pub began_again: bool,
}

struct Failing {
    /// How often it failed with a new change before it.
    count: u32,
    /// How many changes there were before the last time.
    changes: u32,
    /// What it said the last time, as a hash.
    text: u64,
    /// How often in a row it said that again after a change.
    same: u32,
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
            text: 0,
            same: 0,
        });
        // Without a change before it, it had to fail again. The first time counts anyway.
        if failing.count > 0 && failing.changes == all_changes {
            return;
        }
        (failing.count, failing.changes) = (failing.count + 1, all_changes);
        let says_why = call.text.split_whitespace().nth(MIN_WORDS - 1).is_some();
        let text = hash(&without_places(call.text));
        let is_same = std::mem::replace(&mut failing.text, text) == text && says_why;
        failing.same = if is_same { failing.same + 1 } else { 0 };
        if failing.same == 1 {
            self.note = Some(SAME.into());
        }
        if failing.same >= MAX_SAME && !self.began_again {
            failing.same = 0;
            self.is_stuck = true;
        }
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
    /// The command that just failed used the last change. Without this, a model looks for an old copy of the code.
    pub fn used_change(&mut self) {
        if self.note.as_deref() == Some(SAME) {
            self.note = Some(SAME_IN_NEW_CODE.into());
        }
    }

    pub fn note(&mut self) -> Option<String> {
        self.note.take()
    }
}

/// The words of a text without what differs from run to run, and without the numbers of lines, which move with
/// each change.
fn without_places(text: &str) -> String {
    let mut words = Vec::new();
    let mut last = "";
    for word in text.split_whitespace() {
        let is_new_each_time = is_time(word) || word.starts_with("0x") || last.contains("duration");
        last = word;
        if is_new_each_time {
            continue;
        }
        words.push(match word.contains(':') {
            true => word.replace(|c: char| c.is_ascii_digit(), ""),
            false => word.to_owned(),
        });
    }
    words.join(" ")
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A change, and a run that fails and says this.
    fn fail(checks: &mut Checks, text: &str) -> Option<String> {
        edit(checks, "a.rs");
        checks.follow(&Done {
            name: "shell",
            input: &json!({"command": "cargo test"}),
            text,
            image: None,
            failed: true,
        });
        checks.note()
    }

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
    fn a_change_that_makes_no_difference_is_named() {
        let first = "FAIL a.rs:12:5 total is 3 and not 4, duration_ms 1.5, 1 failed in 0.3s";
        let moved = "FAIL a.rs:14:5 total is 3 and not 4, duration_ms 2.5, 1 failed in 0.4s";
        let other = "FAIL a.rs:14:5 total is 5 and not 4, duration_ms 2.5, 1 failed in 0.4s";
        let mut checks = Checks::default();
        assert_eq!(fail(&mut checks, first), None);
        assert!(
            fail(&mut checks, moved)
                .unwrap()
                .contains("exactly the same way")
        );
        let mut checks = Checks::default();
        assert_eq!(fail(&mut checks, first), None);
        assert_eq!(fail(&mut checks, other), None);
        // This does not say why.
        let mut checks = Checks::default();
        assert_eq!(fail(&mut checks, "[exit code 1]"), None);
        assert_eq!(fail(&mut checks, "[exit code 1]"), None);
    }

    #[test]
    fn changes_that_lead_nowhere_are_noticed_once() {
        let text = "FAIL a.rs:12:5 total is 3 and not 4, 1 failed";
        let mut checks = Checks::default();
        let mut stuck_after = |count: u32| {
            for _ in 0..count {
                fail(&mut checks, text);
            }
            let is_stuck = std::mem::take(&mut checks.is_stuck);
            checks.began_again |= is_stuck;
            is_stuck
        };
        assert!(!stuck_after(MAX_SAME));
        assert!(stuck_after(1));
        assert!(!stuck_after(20));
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

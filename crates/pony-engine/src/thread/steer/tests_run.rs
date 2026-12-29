//! Follows whether the tests of the project ran after the last change to its code. A small model likes to
//! try its own function in one line, and then says that it is done although the project no longer loads.

pub mod asked;
mod command;

use std::path::Path;

use super::{
    circles::{Done, changes_files},
    shown::{is_code, is_test},
};

/// Programs that show or move something with such a name, but do not run it.
const NOT_RUNNERS: [&str; 16] = [
    "cat", "cd", "cp", "dir", "echo", "find", "git", "grep", "head", "ls", "mkdir", "mv", "rg",
    "rm", "sed", "tail",
];
/// Programs that run a file. One of a test is run with them too.
const INTERPRETERS: [&str; 7] = ["bun", "deno", "node", "php", "python", "python3", "ruby"];
/// Arguments that show that a command runs tests.
const RUNNERS: [&str; 12] = [
    "test",
    "tests",
    "pytest",
    "unittest",
    "vitest",
    "jest",
    "mocha",
    "nextest",
    "ctest",
    "rspec",
    "phpunit",
    "playwright",
];

/// How often Pony runs the tests itself for one request. A model that could not make them pass by then says so.
const MAX_OWN_RUNS: u32 = 3;
/// After how many commands about a failure, without a change of the code, the model is told to try one.
const MAX_TRIALS: u32 = 4;

#[derive(Default)]
pub struct TestsRun {
    /// The file of code that changed last since the tests ran.
    changed: Option<String>,
    /// The command that ran them last.
    command: Option<String>,
    failed: bool,
    /// How many other commands ran since the tests failed or the code changed.
    trials: u32,
    asked_to_run: bool,
    /// How often Pony ran them itself for this request.
    own_runs: u32,
    asked_about_failure: bool,
}

impl TestsRun {
    /// Follows a call that ran or failed.
    pub fn follow(&mut self, call: &Done) {
        if let Some(path) = changed_code(call) {
            self.changed = Some(path);
            self.trials = 0;
        }
        if call.name == "shell" {
            let command = call.input["command"].as_str().unwrap_or_default().trim();
            if runs_tests(command) {
                self.changed = None;
                self.command = Some(command.to_owned());
                self.failed = call.failed;
                self.trials = 0;
            } else {
                self.trials = if changes_files(call) {
                    0
                } else {
                    self.trials + 1
                };
            }
        }
    }

    /// What to tell a model that only thinks about a failure. A small one turns the same thought over and over, and
    /// would learn more from the tests.
    pub fn try_a_change(&mut self) -> Option<String> {
        if !self.failed || self.trials < MAX_TRIALS {
            return None;
        }
        self.trials = 0;
        Some(format!(
            "{MAX_TRIALS} commands have run since the tests failed, and the code is still the same. Change it now, \
             in the way that seems most likely, and run the tests again: {}\nThey show at once whether it is \
             right, and you can take it back.",
            self.command.as_deref()?
        ))
    }

    /// The step that is left at the end, for a model that writes about its next step instead of taking it.
    pub fn last_step(&self, root: &Path) -> Option<String> {
        let command = self.how_to_run(self.changed.as_ref()?, root)?;
        Some(format!(
            "If all changes are made, the next step is to run the tests. {command}"
        ))
    }

    /// What Pony can run itself, because the model wants to end without it. `None` if the tests ran, or if they
    /// failed again and again.
    pub fn take_command(&mut self, root: &Path) -> Option<String> {
        let changed = self.changed.as_ref()?;
        if self.own_runs == MAX_OWN_RUNS || !root.join(changed).exists() {
            return None;
        }
        let same = self.command.clone().filter(|command| only_tests(command));
        let command = same.or_else(|| Some(command::find(root, changed)?.line()))?;
        self.own_runs += 1;
        Some(command)
    }

    fn how_to_run(&self, changed: &str, root: &Path) -> Option<String> {
        // A file that is gone was only for a try.
        if !root.join(changed).exists() {
            return None;
        }
        match &self.command {
            Some(command) => Some(format!("Run them again: {command}")),
            None => Some(command::find(root, changed)?.in_words()),
        }
    }

    /// What to tell a model that wants to end with this answer. Each thing is said once in a request.
    pub fn note(&mut self, answer: &str, root: &Path) -> Option<String> {
        if let Some(changed) = &self.changed {
            if self.asked_to_run {
                return None;
            }
            let command = self.how_to_run(changed, root)?;
            self.asked_to_run = true;
            return Some(format!(
                "You changed code, but the tests of the project did not run since. {command}\nIf that \
                 takes long, run only those that cover your change. If one fails because of your \
                 change, fix the code. Then answer the person again, and say what the tests showed. If \
                 the person does not want them to run, or they cannot run here, only say so."
            ));
        }
        // An answer that names the failure is honest.
        if !self.failed || self.asked_about_failure || answer.to_lowercase().contains("fail") {
            return None;
        }
        self.asked_about_failure = true;
        Some(format!(
            "The tests failed when they ran last, and your answer does not say so:\n{}\nRead what failed. \
             If your work is the reason, or the person asked for passing tests, fix it and run them again. \
             Otherwise tell the person which tests fail and why.",
            self.command.as_deref()?
        ))
    }
}

/// A file of code that this call changed, if it did. One is enough to know which tests and which compiler belong
/// to the change.
pub fn changed_code(call: &Done) -> Option<String> {
    let is_ours = |path: &str| is_code(path) && !is_only_seen(path);
    let path = match call.name {
        _ if call.failed => return None,
        "edit_file" | "write_file" => call.input["path"].as_str().filter(|path| is_ours(path)),
        "move_code" => call.input["to"].as_str(),
        "rename" => {
            // Below its heading, the result names each line that changed, with its file in front.
            let lines = call.text.lines().skip(1);
            let mut paths = lines.filter_map(|line| Some(line.split_once(':')?.0));
            paths.find(|path| is_ours(path))
        }
        _ => None,
    };
    path.map(str::to_owned)
}

/// Whether a change of this file rather has to be seen than tested.
fn is_only_seen(path: &str) -> bool {
    let path = path.to_lowercase();
    [".css", ".scss", ".sass", ".less", ".html", ".htm", ".svg"]
        .iter()
        .any(|ending| path.ends_with(ending))
}

/// Whether a command does nothing but run tests, so that it can run again without a thought, and its end says
/// whether they passed.
pub fn only_tests(command: &str) -> bool {
    let mut parts = command.split(['&', ';', '\n']).map(str::trim);
    !command.contains(['|', '>', '`', '$'])
        && parts.all(|part| part.is_empty() || part.starts_with("cd ") || runs_tests(part))
}

fn runs_tests(command: &str) -> bool {
    let command = without_quoted(command).to_lowercase().replace('\\', "/");
    command.split(['&', '|', ';', '\n']).any(|part| {
        let mut words = part.split_whitespace();
        let program = words.next().unwrap_or_default();
        let program = program.rsplit('/').next().unwrap_or_default();
        let runs_file = INTERPRETERS.contains(&program);
        !NOT_RUNNERS.contains(&program)
            && (is_runner(program)
                || words.any(|word| is_runner(word) || runs_file && is_test(word)))
    })
}

/// Whether a word is the name of a runner, also as in `--test` and `test:unit`.
fn is_runner(word: &str) -> bool {
    let word = word.trim_start_matches('-');
    RUNNERS.contains(&word.split(':').next().unwrap_or_default())
}

/// Takes out what is between quotes. A piece of code for `node -e` often prints the word "test".
fn without_quoted(command: &str) -> String {
    let mut open = None;
    let keep = |c: &char| match open {
        Some(quote) => {
            if *c == quote {
                open = None;
            }
            false
        }
        None if matches!(c, '"' | '\'') => {
            open = Some(*c);
            false
        }
        None => true,
    };
    command.chars().filter(keep).collect()
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn follow(tests: &mut TestsRun, name: &str, input: &Value, failed: bool) {
        tests.follow(&Done {
            name,
            input,
            text: "",
            image: None,
            failed,
        });
    }

    fn edit(tests: &mut TestsRun, path: &str) {
        follow(tests, "edit_file", &json!({ "path": path }), false);
    }

    fn run(tests: &mut TestsRun, command: &str, failed: bool) {
        follow(tests, "shell", &json!({ "command": command }), failed);
    }

    /// A project of Node with a test.
    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let package = r#"{"scripts": {"test": "node --test"}}"#;
        std::fs::write(dir.path().join("package.json"), package).unwrap();
        std::fs::create_dir(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/a.js"), "").unwrap();
        dir
    }

    #[test]
    fn code_that_was_not_tested_leads_to_one_note() {
        let (dir, mut tests) = (project(), TestsRun::default());
        edit(&mut tests, "README.md");
        edit(&mut tests, "style.css");
        assert_eq!(tests.note("Done.", dir.path()), None);
        edit(&mut tests, "src/a.js");
        run(&mut tests, "node -e \"console.log('test 1')\"", false);
        let note = tests.note("Done.", dir.path()).unwrap();
        assert!(note.contains("npm test"), "{note}");
        assert_eq!(tests.note("Done.", dir.path()), None);
    }

    #[test]
    fn a_rename_counts_if_it_changed_code() {
        let result =
            |line: &str| format!("Renamed a to b. These lines changed:\nREADME.md:1: b\n{line}");
        for (text, counts) in [(result(""), false), (result("src/a.js:3: b();"), true)] {
            let (dir, mut tests) = (project(), TestsRun::default());
            tests.follow(&Done {
                name: "rename",
                input: &json!({"old_name": "a", "new_name": "b"}),
                text: &text,
                image: None,
                failed: false,
            });
            assert_eq!(tests.note("Done.", dir.path()).is_some(), counts, "{text}");
        }
    }

    #[test]
    fn tests_that_ran_are_enough() {
        let (dir, mut tests) = (project(), TestsRun::default());
        edit(&mut tests, "src/a.js");
        run(&mut tests, "cd x && npm test 2>&1 | tail -5", false);
        assert_eq!(tests.note("Done.", dir.path()), None);
        edit(&mut tests, "src/a.js");
        let note = tests.note("Done.", dir.path()).unwrap();
        assert!(note.contains("Run them again: cd x && npm test"), "{note}");
    }

    #[test]
    fn pony_runs_only_what_is_surely_tests() {
        let (dir, mut tests) = (project(), TestsRun::default());
        assert_eq!(tests.take_command(dir.path()), None);
        edit(&mut tests, "src/a.js");
        assert_eq!(tests.take_command(dir.path()).as_deref(), Some("npm test"));
        run(&mut tests, "node --test test", true);
        assert_eq!(tests.take_command(dir.path()), None);
        edit(&mut tests, "src/a.js");
        let command = tests.take_command(dir.path());
        assert_eq!(command.as_deref(), Some("node --test test"));
        run(&mut tests, "git add -A && npm test | tail -5", false);
        edit(&mut tests, "src/a.js");
        assert_eq!(tests.take_command(dir.path()).as_deref(), Some("npm test"));
        assert_eq!(tests.take_command(dir.path()), None);
        assert!(!only_tests("rm -r build && npm test"));
        assert!(only_tests("cd ui && npm test"));
    }

    #[test]
    fn a_failure_that_the_answer_hides_leads_to_one_note() {
        let mut tests = TestsRun::default();
        run(&mut tests, "node --test", true);
        let root = Path::new("nowhere");
        assert_eq!(tests.note("One test fails: a.", root), None);
        assert!(
            tests
                .note("All done.", root)
                .unwrap()
                .contains("node --test")
        );
        assert_eq!(tests.note("All done.", root), None);
        run(&mut tests, "cargo test", false);
        tests.asked_about_failure = false;
        assert_eq!(tests.note("All done.", root), None);
    }

    #[test]
    fn a_failure_that_is_only_looked_at_leads_to_a_note() {
        let mut tests = TestsRun::default();
        let look = |tests: &mut TestsRun| {
            run(tests, "node -e 1", false);
            tests.try_a_change()
        };
        assert!((0..9).all(|_| look(&mut tests).is_none()));
        run(&mut tests, "node --test", true);
        assert!((1..MAX_TRIALS).all(|_| look(&mut tests).is_none()));
        assert!(look(&mut tests).unwrap().contains("again: node --test"));
        assert_eq!(look(&mut tests), None);
        for _ in 0..9 {
            edit(&mut tests, "src/a.js");
            assert_eq!(look(&mut tests), None);
        }
    }

    #[test]
    fn commands_that_run_tests_are_known() {
        for command in [
            "npm test",
            "cd app; python3 -m pytest -q",
            "cargo test --workspace",
            "node test/a.js",
            "npm run test:unit",
            "go test ./...",
        ] {
            assert!(runs_tests(command), "{command}");
        }
        for command in [
            "cat test/a.js",
            "ls tests && git add test",
            "node a.js",
            "python latest.py",
        ] {
            assert!(!runs_tests(command), "{command}");
        }
    }
}

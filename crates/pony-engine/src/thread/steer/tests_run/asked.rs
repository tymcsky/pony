//! Finds out whether a request begins with a run of the tests. A small model otherwise looks around for a long time
//! before it sees what fails, although that is the best place to start.

use std::path::Path;

use super::{command, only_tests};

/// How people say that there are tests that fail.
const FAILING: [&str; 8] = [
    "tests fail",
    "test fails",
    "tests are failing",
    "test is failing",
    "failing test",
    "failed test",
    "tests pass",
    "test pass",
];
/// What can stand before the command.
const BEFORE: [&str; 6] = ["run", "please", "first", "now", "just", "then"];
/// A file for each language, to find the tests of the project as a whole.
const FILES: [&str; 4] = ["a.js", "a.py", "a.rs", "a.go"];

/// The command that shows what fails. `None` if the request is about something else, or if nothing tells how the
/// tests run.
pub fn command(request: &str, root: &Path) -> Option<String> {
    if let Some(command) = named(request) {
        return Some(command.to_owned());
    }
    let request = request.to_lowercase();
    if !FAILING.iter().any(|words| request.contains(words)) {
        return None;
    }
    let mut found = FILES.iter().filter_map(|file| command::find(root, file));
    let command = found.next()?;
    // With two languages it is not clear which one is meant.
    found.next().is_none().then(|| command.line())
}

/// The command in "Run `npm test`". One that comes later in a sentence may be for the end of the work.
fn named(request: &str) -> Option<&str> {
    let mut parts = request.split('`');
    while let (Some(text), Some(command)) = (parts.next(), parts.next()) {
        let sentence = text.rsplit(['.', '!', '?', ':', '\n']).next()?;
        let mut words = sentence.split_whitespace().map(str::to_lowercase);
        let is_order = sentence.trim_end().to_lowercase().ends_with("run")
            && words.all(|word| BEFORE.contains(&word.trim_end_matches(',')));
        if is_order && only_tests(command) {
            return Some(command.trim());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_request_that_begins_with_tests_has_a_command() {
        let dir = tempfile::tempdir().unwrap();
        let command = |request: &str| command(request, dir.path()).unwrap_or_default();
        assert_eq!(command("Run `node --test`. Some fail."), "node --test");
        assert_eq!(
            command("I changed `a.js`. Please run `npm test` and fix it"),
            "npm test"
        );
        assert_eq!(command("Add x. When it is done, run `npm test`."), "");
        assert_eq!(command("Do not run `npm test`"), "");
        assert_eq!(command("Run `npm publish`"), "");
        assert_eq!(command("Run `npm test && npm publish`"), "");

        assert_eq!(command("Some tests fail, fix them"), "");
        std::fs::write(dir.path().join("Cargo.toml"), "").unwrap();
        assert_eq!(command("Some tests fail, fix them"), "cargo test");
        assert_eq!(command("Make the failing test pass"), "cargo test");
        assert_eq!(command("Write a test for a.rs"), "");
        std::fs::write(dir.path().join("go.mod"), "").unwrap();
        assert_eq!(command("Some tests fail, fix them"), "");
    }
}

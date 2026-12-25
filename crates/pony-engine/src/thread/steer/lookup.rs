//! Notices when the model should look something up on the web: when an error comes back although it
//! tried to fix it, or when the person writes again about work that rests only on what it remembers.

use std::collections::{HashMap, HashSet};

use pony_tools::clip;
use serde_json::Value;

use super::circles::{Done, changes_files};

/// How often an error comes back after a change before the model is told.
const MAX_RETURNS: u32 = 2;
/// The same for errors that differ only in the names in them, such as one unknown function after the
/// other. In new code, a few of these are normal.
const MAX_SIMILAR: u32 = 3;
/// How often the model is told in one request.
const MAX_NOTES: u32 = 2;
/// How much of an error counts.
const ERROR_BYTES: usize = 200;
/// How many errors of one result count. The rest mostly follows from the first ones.
const MAX_ERRORS: usize = 5;
/// How many of the pages that the model loaded are named after a summary.
const MAX_PAGES: usize = 20;
const QUOTES: [char; 7] = ['"', '\'', '`', '‘', '’', '“', '”'];

/// Told with a message of the person after changes for which nothing was looked up. Whether they are
/// unhappy is for the model to see, in whatever language they write.
const STILL_WRONG: &str = "You looked nothing up on the web for your last changes. If the person says \
                           here that something is still not right, or not like the thing that they \
                           named, do not adjust it from memory again. Search first for how it really \
                           works, with its name in the query, and open the best page.";

#[derive(Default)]
pub struct Lookup {
    /// Whether the model can search the web.
    pub can_search: bool,
    /// How many changes there were.
    changes: u32,
    /// Whether something changed since the model looked something up.
    from_memory: bool,
    /// How often errors came since then.
    errors: HashMap<String, Seen>,
    /// The errors that the model heard about. Once is enough, because some are harmless and come with
    /// every run.
    told: HashSet<String>,
    /// An error that the model has to hear about.
    came_back: Option<String>,
    notes: u32,
    /// The addresses of the pages that it loaded, the latest last.
    pages: Vec<String>,
}

struct Seen {
    /// How often it came back after a change.
    returns: u32,
    /// How many changes there were when it last came.
    changes: u32,
}

impl Lookup {
    /// Begins a new request.
    pub fn start(&mut self) {
        self.notes = 0;
    }

    /// What to tell the model with a message of the person.
    pub fn with_message(&self) -> Option<&'static str> {
        (self.can_search && self.from_memory).then_some(STILL_WRONG)
    }

    /// Follows a call that ran or failed, with its whole result.
    pub fn follow(&mut self, call: &Done) {
        match call.name {
            "web_search" | "web_fetch" if !call.failed => self.look_up(call.name, call.input),
            "shell" | "background_output" | "open_app" | "use_app" => self.add_errors(call.text),
            _ => {}
        }
        if changes_files(call) {
            self.changes += 1;
            self.from_memory = true;
        }
    }

    /// Takes up a call of a saved conversation.
    pub fn resume(&mut self, name: &str, input: &Value) {
        match name {
            "web_search" | "web_fetch" => self.look_up(name, input),
            "edit_file" | "write_file" => self.from_memory = true,
            _ => {}
        }
    }

    fn look_up(&mut self, name: &str, input: &Value) {
        self.from_memory = false;
        self.errors.clear();
        self.came_back = None;
        if name == "web_fetch"
            && let Some(url) = input["url"].as_str()
        {
            self.pages.retain(|page| page != url);
            self.pages.push(url.into());
            let extra = self.pages.len().saturating_sub(MAX_PAGES);
            self.pages.drain(..extra);
        }
    }

    fn add_errors(&mut self, text: &str) {
        // One result counts once for each error, however often it has it.
        let mut found = HashSet::new();
        let errors = text
            .lines()
            .filter_map(|line| Some((line, error_in(line)?)));
        for (line, error) in errors.take(MAX_ERRORS) {
            let similar = format!("like {}", without_names(&error));
            let keys = [(error, MAX_RETURNS), (similar, MAX_SIMILAR)];
            if keys.iter().any(|(key, _)| self.told.contains(key)) {
                continue;
            }
            let mut comes_back = false;
            for (key, max) in &keys {
                if found.insert(key.clone()) {
                    comes_back |= self.count(key) >= *max;
                }
            }
            if comes_back && self.came_back.is_none() {
                self.came_back = Some(clip(line.trim(), ERROR_BYTES));
                self.told.extend(keys.map(|(key, _)| key));
            }
        }
    }

    /// Counts an error. Returns how often it came back after a change.
    fn count(&mut self, error: &str) -> u32 {
        let changes = self.changes;
        let new = Seen {
            returns: 0,
            changes,
        };
        let seen = self.errors.entry(error.into()).or_insert(new);
        seen.returns += u32::from(seen.changes < changes);
        seen.changes = changes;
        seen.returns
    }

    /// What to tell the model after a reply with calls.
    pub fn note(&mut self) -> Option<String> {
        let error = self.came_back.take()?;
        if !self.can_search || self.notes >= MAX_NOTES {
            return None;
        }
        self.notes += 1;
        Some(format!(
            "You changed something to fix this error, but it or one like it came back:\n{error}\nIf \
             it is about something that you did not write, such as a library, an engine, a tool or \
             a file format, do not guess again. Search the web now, with its name, its version and \
             the exact words of the error or the function that you need, and open the best page. If \
             the cause is in the project's own code, or the message is harmless, go on."
        ))
    }

    /// What a summary must not lose.
    pub fn state(&self) -> String {
        match self.pages.is_empty() {
            true => String::new(),
            false => format!(
                "\nYou already loaded these web pages: {}\nLoad one of them again only if you need a \
                 detail that the summary does not have.\n",
                self.pages.join(", ")
            ),
        }
    }
}

/// The error in a line of output, in small letters and without numbers, which can change each time.
/// `None` if the line has none, or only says that a check of the project's own code failed.
fn error_in(line: &str) -> Option<String> {
    let line = line.to_lowercase();
    let start = ["error", "exception:", "fatal:"]
        .iter()
        .filter_map(|word| line.find(word))
        .filter(|start| is_message(&line[*start..]))
        .min()?;
    let error: String = line[start..]
        .chars()
        .filter(|c| !c.is_ascii_digit())
        .collect();
    let error = error.split_whitespace().collect::<Vec<_>>().join(" ");
    let is_own = line.contains("assert") || error.contains("test failed");
    // PowerShell repeats an error in pieces.
    let is_echo = error.contains("remoteexception");
    (names_something(&error) && !is_own && !is_echo).then(|| clip(&error, ERROR_BYTES))
}

/// Whether an error has something in it to search for: a name in quotes, a code, a call or a path.
/// Others are too general, such as a warning that a program prints at each start.
fn names_something(error: &str) -> bool {
    let has_code = error.starts_with("error[") || error.starts_with("error ");
    has_code || error.contains(QUOTES) || error.contains(['(', '/', '\\', '_'])
}

/// Tells `error: …`, `error[E0308]: …` and `error TS2339: …` from text about errors.
fn is_message(text: &str) -> bool {
    let Some((head, _)) = text.split_once(':') else {
        return false;
    };
    let code = head.trim_start_matches("error").trim();
    let is_code = code.len() < 12 && code.contains(|c: char| c.is_ascii_digit());
    code.is_empty() || is_code || matches!(head, "exception" | "fatal")
}

/// The error without what is in quotes.
fn without_names(error: &str) -> String {
    let parts = error.split(QUOTES);
    parts.step_by(2).collect::<Vec<_>>().join("_")
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn call(lookup: &mut Lookup, name: &str, input: Value, text: &str) {
        lookup.follow(&Done {
            name,
            input: &input,
            text,
            image: None,
            failed: false,
        });
    }

    fn edit(lookup: &mut Lookup) {
        call(lookup, "edit_file", json!({"path": "a"}), "Changed a.");
    }

    fn run(lookup: &mut Lookup, text: &str) -> Option<String> {
        call(lookup, "shell", json!({"command": "run"}), text);
        lookup.note()
    }

    fn with_search() -> Lookup {
        Lookup {
            can_search: true,
            ..Lookup::default()
        }
    }

    const ERROR: &str = "tool : ERROR: Unknown key 'speed' in main.cfg:20";

    #[test]
    fn an_error_that_comes_back_is_to_be_looked_up() {
        let mut lookup = with_search();
        assert_eq!(run(&mut lookup, ERROR), None);
        // Without a change it is no surprise.
        assert_eq!(run(&mut lookup, ERROR), None);
        edit(&mut lookup);
        assert_eq!(run(&mut lookup, ERROR), None);
        edit(&mut lookup);
        let note = run(&mut lookup, &ERROR.replace("20", "26")).unwrap();
        assert!(
            note.contains("Unknown key 'speed' in main.cfg:26"),
            "{note}"
        );
        edit(&mut lookup);
        assert_eq!(run(&mut lookup, ERROR), None);
    }

    #[test]
    fn a_search_starts_the_count_again() {
        let mut lookup = with_search();
        run(&mut lookup, ERROR);
        edit(&mut lookup);
        run(&mut lookup, ERROR);
        call(&mut lookup, "web_search", json!({"query": "x"}), "1. x");
        edit(&mut lookup);
        assert_eq!(run(&mut lookup, ERROR), None);
        // A model without the tool is not sent to it.
        lookup.can_search = false;
        for _ in 0..3 {
            edit(&mut lookup);
            assert_eq!(run(&mut lookup, ERROR), None);
        }
    }

    #[test]
    fn one_unknown_name_after_the_other_counts_too() {
        let mut lookup = with_search();
        let mut notes = ["a", "b", "c", "d"].map(|name| {
            edit(&mut lookup);
            run(
                &mut lookup,
                &format!("TypeError: app.{name}() is no function: '{name}'"),
            )
        });
        // The part outside the quotes differs, so these are different errors.
        assert!(notes.iter().all(Option::is_none));
        notes = ["a", "b", "c", "d"].map(|name| {
            edit(&mut lookup);
            run(
                &mut lookup,
                &format!("error[E0425]: cannot find function `{name}`"),
            )
        });
        assert!(notes[..3].iter().all(Option::is_none) && notes[3].is_some());
    }

    #[test]
    fn only_messages_about_errors_count() {
        for line in [
            "src/a.ts(3,4): error TS2339: Property 'x' does not exist",
            "error[E0308]: mismatched types",
            "java.lang.Exception: no field `x`",
            "fatal: '/tmp/x' is not a repository",
        ] {
            assert!(error_in(line).is_some(), "{line}");
        }
        for line in [
            "0 errors, 2 warnings: 'x'",
            "let error = parse(\"x\");",
            "ERROR: Failed to read the root certificate store.",
            "AssertionError: 'a' != 'b'",
            "error: test failed, to rerun pass `--lib`",
            "  + CategoryInfo : (ERROR: Failed 'x':String) [], RemoteException",
        ] {
            assert_eq!(error_in(line), None, "{line}");
        }
    }

    #[test]
    fn a_message_after_changes_from_memory_comes_with_a_hint() {
        let mut lookup = with_search();
        assert_eq!(lookup.with_message(), None);
        edit(&mut lookup);
        assert_eq!(lookup.with_message(), Some(STILL_WRONG));
        call(&mut lookup, "web_search", json!({"query": "x"}), "1. x");
        assert_eq!(lookup.with_message(), None);
        lookup.resume("write_file", &json!({"path": "a"}));
        assert_eq!(lookup.with_message(), Some(STILL_WRONG));
        lookup.can_search = false;
        assert_eq!(lookup.with_message(), None);
    }

    #[test]
    fn a_summary_names_the_pages() {
        let mut lookup = with_search();
        assert_eq!(lookup.state(), "");
        for page in ["https://a.org/1", "https://a.org/2", "https://a.org/1"] {
            call(&mut lookup, "web_fetch", json!({ "url": page }), "text");
        }
        let state = lookup.state();
        assert!(
            state.contains(": https://a.org/2, https://a.org/1\n"),
            "{state}"
        );
    }
}

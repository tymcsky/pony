//! Says how a command ended, so that the model does not take a harmless exit code for a failure, or
//! silence for a success.

use std::process::ExitStatus;

use crate::ShellKind;

const AFTER: &str = include_str!("outcome.ps1");
/// How PowerShell's note about errors that it was told to ignore starts.
const IGNORED: &str = "[Ignored ";

/// What PowerShell runs after a command, to set the exit code. With `notes`, it also prints what
/// it would keep to itself.
pub(crate) fn after_powershell(notes: bool) -> String {
    let lines = AFTER.lines().filter(|line| !line.starts_with('#'));
    let mut after = lines.collect::<Vec<_>>().join("\n");
    if notes {
        after.push_str("\n$PonyNotes");
    }
    after + "\n$Host.SetShouldExit($PonyExit)"
}

/// Whether a command printed nothing but PowerShell's note about ignored errors.
pub(crate) fn only_ignored_errors(output: &str) -> bool {
    output.trim_start().starts_with(IGNORED)
}

pub(crate) struct Outcome {
    /// The output, and how the command ended.
    pub text: String,
    pub is_error: bool,
}

pub(crate) fn describe(
    script: &str,
    shell: ShellKind,
    status: ExitStatus,
    output: &str,
) -> Outcome {
    let is_silent = output.trim().is_empty();
    let last = Last::of(script, shell);
    let search = last.as_ref().and_then(Last::search);
    let code = status.code();
    let meaning = match (&last, code) {
        (Some(last), Some(1)) => last.meaning_of_one(script, shell, output),
        _ => None,
    };

    let mut notes = Vec::new();
    let found_nothing = search.is_some() && (is_silent || meaning == Some(NOTHING_FOUND));
    match (code, meaning) {
        (Some(0), _) if is_silent && search.is_some() => {
            notes.push("[exit code 0: the search found nothing]".into());
        }
        (Some(0), _) if is_silent => {
            notes.push("The command printed nothing. It ended with exit code 0.".into());
        }
        (Some(0), _) => {}
        (Some(code), Some(meaning)) => notes.push(format!("[exit code {code}: {meaning}]")),
        (Some(code), None) => {
            // `exit` ends the script anywhere, so its last command may not even have run.
            let of = last.as_ref().filter(|last| {
                last.has_others && !last.is_joined && !may_stop_early(script, shell)
            });
            notes.push(match of {
                Some(last) => format!(
                    "[exit code {code}, from the last command: {}]",
                    shorten(&last.text)
                ),
                None => format!("[exit code {code}]"),
            });
        }
        (None, _) => notes.push(format!("[{status}]")),
    }
    if let (true, Some(search)) = (found_nothing, &search) {
        if search.is_piped {
            notes.push(
                "[That does not show that the program before the search worked. Look at its whole \
                 output if you need to know.]"
                    .into(),
            );
        }
        notes.extend(search.literal_bar());
    }

    let mut text = output.to_owned();
    if is_silent {
        text.clear();
    } else if !notes.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    Outcome {
        text: text + &notes.join("\n"),
        is_error: code != Some(0) && meaning.is_none(),
    }
}

const NOTHING_FOUND: &str = "nothing was found, which is not a failure";
const DIFFERENT: &str = "there are differences, which is not a failure";
const FALSE: &str = "the condition is false, which is not a failure";

/// The last statement of a script.
struct Last {
    text: String,
    /// The words of each part of its pipeline, without their quotes.
    parts: Vec<Vec<String>>,
    /// Whether there are statements before it.
    has_others: bool,
    /// Whether it only ran because something before it, other than `cd`, succeeded.
    is_joined: bool,
    /// Whether it only ran because a `cd` before it succeeded.
    after_cd: bool,
}

/// A part of a pipeline that searches in text.
struct Search<'a> {
    words: &'a [String],
    /// Whether it searches in what another program prints.
    is_piped: bool,
}

impl Last {
    /// `None` if the script is not plain enough to be sure.
    fn of(script: &str, shell: ShellKind) -> Option<Self> {
        let is_powershell = shell == ShellKind::PowerShell;
        let escape = if is_powershell { '`' } else { '\\' };
        let mut last = Last {
            text: String::new(),
            parts: vec![Vec::new()],
            has_others: false,
            is_joined: false,
            after_cd: false,
        };
        // The word that is being read. `None` between words.
        let mut word: Option<String> = None;
        let mut chars = script.trim().chars().peekable();
        while let Some(c) = chars.next() {
            let mut whole = c.to_string();
            match c {
                // Also at the end of a line that goes on in the next one.
                _ if c == escape => {
                    let next = chars.next()?;
                    whole.push(next);
                    if next != '\n' {
                        word.get_or_insert_default().push(next);
                    }
                }
                '\'' | '"' => {
                    let word = word.get_or_insert_default();
                    // A text over several lines has other rules.
                    if is_powershell && word.ends_with('@') {
                        return None;
                    }
                    loop {
                        let next = chars.next()?;
                        whole.push(next);
                        if next == c {
                            break;
                        }
                        if c == '"' && (next == '$' && chars.peek() == Some(&'(')) {
                            return None;
                        }
                        if c == '"' && next == '`' && !is_powershell {
                            return None;
                        }
                        word.push(next);
                        if c == '"' && next == escape {
                            let escaped = chars.next()?;
                            whole.push(escaped);
                            word.push(escaped);
                        }
                    }
                }
                '`' | '#' | '(' | ')' | '{' | '}' | '‘' | '’' | '‚' | '‛' | '“' | '”' | '„' =>
                {
                    return None;
                }
                '<' if chars.peek() == Some(&'<') => return None,
                '|' if chars.peek() == Some(&'|') => return None,
                '|' => {
                    last.add(&mut word);
                    last.parts.push(Vec::new());
                }
                '&' if chars.peek() == Some(&'&') => {
                    whole.extend(chars.next());
                    last.add(&mut word);
                    let is_cd = last.parts.len() == 1
                        && last.parts[0].first().is_some_and(|name| name == "cd");
                    last.is_joined |= !is_cd;
                    last.after_cd |= is_cd;
                    last.parts = vec![Vec::new()];
                }
                // `2>&1`, or PowerShell's way to run a program with quotes around its name.
                '&' if last.text.ends_with('>') || (is_powershell && word.is_none()) => {
                    word.get_or_insert_default();
                }
                '&' => return None,
                '\n' if last.goes_on(&word) => {}
                ';' | '\n' => {
                    last.add(&mut word);
                    if chars.clone().all(|c| c.is_whitespace() || c == ';') {
                        break;
                    }
                    let has_others = last.has_others || !last.text.trim().is_empty();
                    last = Last {
                        text: String::new(),
                        parts: vec![Vec::new()],
                        has_others,
                        is_joined: false,
                        after_cd: false,
                    };
                    continue;
                }
                _ if c.is_whitespace() => last.add(&mut word),
                _ => word.get_or_insert_default().push(c),
            }
            last.text.push_str(&whole);
        }
        last.add(&mut word);
        last.text = last.text.trim().into();
        last.parts
            .iter()
            .all(|part| !part.is_empty())
            .then_some(last)
    }

    /// Whether a line that ends here continues in the next one.
    fn goes_on(&self, word: &Option<String>) -> bool {
        word.is_none() && self.parts.last().is_some_and(Vec::is_empty) && !self.text.is_empty()
    }

    fn add(&mut self, word: &mut Option<String>) {
        if let (Some(word), Some(part)) = (word.take(), self.parts.last_mut())
            && !(word.is_empty() && part.is_empty())
        {
            part.push(word);
        }
    }

    fn search(&self) -> Option<Search<'_>> {
        let index = self.parts.iter().rposition(|words| is_search(words))?;
        Some(Search {
            words: &self.parts[index],
            is_piped: index > 0 && !prints_files(&self.parts[index - 1]),
        })
    }

    /// What exit code 1 means, if it is no failure.
    fn meaning_of_one(&self, script: &str, shell: ShellKind, output: &str) -> Option<&'static str> {
        let words = self.parts.last()?;
        let has = |options: &[&str]| words.iter().any(|word| options.contains(&word.as_str()));
        let meaning = match program(words).as_str() {
            // In PowerShell, these are other names for its own commands.
            "where" | "diff" | "fc" if shell == ShellKind::PowerShell && !names_file(words) => {
                return None;
            }
            "grep" | "egrep" | "fgrep" | "zgrep" | "rg" | "pgrep" | "findstr" | "where"
            | "which" => NOTHING_FOUND,
            "diff" | "cmp" | "fc" => DIFFERENT,
            "test" | "[" | "[[" => FALSE,
            "git" if is_search(words) => NOTHING_FOUND,
            "git" if has(&["diff"]) && has(&["--exit-code", "--quiet", "--no-index"]) => DIFFERENT,
            _ => return None,
        };
        // Something before it may have failed instead.
        if self.is_joined || may_stop_early(script, shell) {
            return None;
        }
        if self.after_cd && output.contains("cd: ") {
            return None;
        }
        // PowerShell reports a failure anywhere in the pipeline.
        let is_unclear = shell == ShellKind::PowerShell && self.parts.len() > 1;
        (!is_unclear || output.trim().is_empty()).then_some(meaning)
    }
}

impl Search<'_> {
    /// Explains why a pattern such as `one|two` finds nothing, if the search takes the `|` literally.
    fn literal_bar(&self) -> Option<String> {
        let pattern = self.words[1..].iter().find(|word| {
            let mut parts = word.split('|');
            let mut before = parts.next().unwrap_or_default();
            parts.any(|after| {
                let is_choice = before.ends_with(|c: char| c.is_alphanumeric())
                    && after.starts_with(|c: char| c.is_alphanumeric());
                before = after;
                is_choice
            })
        })?;
        let short = |letters: &[char]| {
            self.words[1..].iter().any(|word| {
                let is_short = word.starts_with('-') && !word.starts_with("--");
                is_short && word.contains(letters)
            })
        };
        let has = |option: &str| self.words.iter().any(|word| word == option);
        let how = match program(self.words).as_str() {
            "select-string" | "sls" => {
                let mut options = self.words[1..].iter().map(|word| word.to_lowercase());
                let is_simple = |word: String| word.len() > 1 && "-simplematch".starts_with(&word);
                options.any(is_simple).then_some("leave out -SimpleMatch")
            }
            "grep" | "zgrep" | "git" => {
                let is_extended =
                    short(&['E', 'P']) || has("--extended-regexp") || has("--perl-regexp");
                (!is_extended).then_some("add -E")
            }
            "fgrep" => Some("use grep -E"),
            "rg" => (short(&['F']) || has("--fixed-strings")).then_some("leave out -F"),
            "findstr" => Some("put spaces between them instead of |"),
            _ => None,
        }?;
        Some(format!(
            "[This search looks for \"{}\" as it is, with the |. To find any of these texts, {how}.]",
            shorten(pattern)
        ))
    }
}

/// The program that these words run, in lower case and without its folder and `.exe`.
fn program(words: &[String]) -> String {
    let name = words.first().map_or("", String::as_str).to_lowercase();
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    name.strip_suffix(".exe").unwrap_or(name).into()
}

fn names_file(words: &[String]) -> bool {
    let name = words.first().map(|name| name.to_lowercase());
    name.is_some_and(|name| name.ends_with(".exe"))
}

fn is_search(words: &[String]) -> bool {
    match program(words).as_str() {
        "grep" | "egrep" | "fgrep" | "zgrep" | "rg" | "findstr" | "select-string" | "sls" => true,
        "git" => words.get(1).is_some_and(|word| word == "grep"),
        _ => false,
    }
}

/// Whether a command only prints files or their names, so that nothing can go wrong unseen.
fn prints_files(words: &[String]) -> bool {
    [
        "cat",
        "type",
        "gc",
        "get-content",
        "ls",
        "dir",
        "gci",
        "get-childitem",
        "echo",
        "find",
        "head",
        "tail",
    ]
    .contains(&program(words).as_str())
}

/// Whether the script could end before its last command.
fn may_stop_early(script: &str, shell: ShellKind) -> bool {
    let script = script.to_lowercase();
    let signs: &[&str] = match shell {
        ShellKind::Posix => &["exit", "set -", "exec", "trap", "return"],
        ShellKind::PowerShell => &["exit", "throw", "stop", "return"],
    };
    signs.iter().any(|sign| script.contains(sign))
}

fn shorten(text: &str) -> String {
    const MAX: usize = 100;
    let mut line = text.lines().next().unwrap_or_default().to_owned();
    if line.chars().count() > MAX {
        line = line.chars().take(MAX).collect();
    }
    if line.len() < text.len() {
        line.push_str(" …");
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use ShellKind::{Posix, PowerShell};

    fn status(code: i32) -> ExitStatus {
        #[cfg(unix)]
        let status = std::os::unix::process::ExitStatusExt::from_raw(code << 8);
        #[cfg(windows)]
        let status = std::os::windows::process::ExitStatusExt::from_raw(code as u32);
        status
    }

    #[test]
    fn exit_code_1_is_only_harmless_where_it_has_another_meaning() {
        for (script, shell, output) in [
            ("grep -rn x src", Posix, ""),
            ("cd src && grep x *", Posix, ""),
            ("echo a; grep x b", Posix, "a\n"),
            ("cat a | grep 'x; y' ", Posix, ""),
            ("cat a |\n  /usr/bin/grep x 2>&1", Posix, ""),
            ("cat a \\\n | rg x;", Posix, ""),
            ("git grep x", Posix, ""),
            ("diff a b", Posix, "1c1\n"),
            ("git diff --no-index a b", Posix, "+x\n"),
            ("test -f a", Posix, ""),
            ("[ -f a ]", Posix, ""),
            ("which godot", Posix, ""),
            (
                "where.exe godot",
                PowerShell,
                "INFO: Could not find files\n",
            ),
            ("npm ls | findstr godot", PowerShell, ""),
            (
                "& 'C:\\Program Files\\Git\\bin\\grep.exe' x a",
                PowerShell,
                "",
            ),
        ] {
            let outcome = describe(script, shell, status(1), output);
            assert!(!outcome.is_error, "{script}");
            assert!(outcome.text.contains("[exit code 1: "), "{}", outcome.text);
            assert!(outcome.text.starts_with(output), "{}", outcome.text);
            assert!(
                describe(script, shell, status(2), output).is_error,
                "{script}"
            );
        }
        for (script, shell, output) in [
            ("cargo test", Posix, ""),
            ("grep x a | node b.js", Posix, ""),
            ("cargo test && grep x a", Posix, ""),
            (
                "cd nope && grep x a",
                Posix,
                "bash: line 1: cd: nope: No such file\n",
            ),
            ("set -e; cargo test; grep x a", Posix, ""),
            ("grep x a || cargo test", Posix, ""),
            ("cargo test & grep x a", Posix, ""),
            ("(cargo test; grep x a)", Posix, ""),
            ("echo \"$(grep x a)\"", Posix, ""),
            ("cat <<END\ngrep x a\nEND", Posix, ""),
            ("cargo test # ; grep x a", Posix, ""),
            ("echo 'a; grep x'", Posix, ""),
            ("git diff", Posix, ""),
            ("diff a b", PowerShell, ""),
            // Either of the two may have failed.
            ("npm test | findstr x", PowerShell, "x\n"),
        ] {
            assert!(
                describe(script, shell, status(1), output).is_error,
                "{script}"
            );
        }
    }

    #[test]
    fn silence_is_not_called_a_success() {
        let say = |script: &str, shell, code| describe(script, shell, status(code), "").text;
        let run = "& .\\godot.exe --quit 2>&1 | Select-String -Pattern \"Parse Error|Failed\"";
        let simple = say(&format!("{run} -SimpleMatch"), PowerShell, 0);
        assert!(simple.contains("the search found nothing"), "{simple}");
        assert!(
            simple.contains("does not show that the program"),
            "{simple}"
        );
        assert!(simple.contains("leave out -SimpleMatch"), "{simple}");
        let plain = say(&format!("{run} | Select-Object -First 3"), PowerShell, 0);
        assert!(plain.contains("does not show") && !plain.contains("leave out"));
        let files = say("Get-Content a.txt | sls error", PowerShell, 0);
        assert_eq!(files, "[exit code 0: the search found nothing]");

        assert!(say("make 2>&1 | grep 'error|fail'", Posix, 1).contains("add -E"));
        assert!(!say("make 2>&1 | grep -iE 'error|fail'", Posix, 1).contains("add -E"));
        assert!(!say("grep '| a |' b.md", Posix, 1).contains("add -E"));
        assert!(!say("grep 'a\\|b' c", Posix, 1).contains("add -E"));
        assert!(say("findstr \"a|b\" c", PowerShell, 1).contains("spaces"));
        let nothing = say("true", Posix, 0);
        assert_eq!(
            nothing,
            "The command printed nothing. It ended with exit code 0."
        );
    }

    #[test]
    fn the_last_command_is_named_if_there_are_others() {
        let say = |script| describe(script, Posix, status(3), "a").text;
        assert_eq!(say("node a.js"), "a\n[exit code 3]");
        assert_eq!(
            say("ls; node --version 2>/dev/null"),
            "a\n[exit code 3, from the last command: node --version 2>/dev/null]"
        );
        for unclear in ["ls; exit 3", "ls; a && b", "ls; (a; b)"] {
            assert_eq!(say(unclear), "a\n[exit code 3]");
        }
    }
}

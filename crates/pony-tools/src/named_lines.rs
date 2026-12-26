//! Shows the lines of code that the output of a failed command only names by number. A model remembers a test
//! file roughly, so it takes `a.test.js:13` for the line that it finds most likely, and fixes the wrong thing.

use std::path::PathBuf;

use crate::{ToolContext, clip, paths};

const MAX_LINES: usize = 5;
const LINE_BYTES: usize = 200;
/// Longer files are hardly written by a person.
const MAX_FILE_BYTES: u64 = 1_000_000;
/// Folders with code of others. The reason is hardly ever there.
const OF_OTHERS: [&str; 6] = [
    "node_modules",
    "site-packages",
    "vendor",
    "target",
    "dist",
    "build",
];

/// The lines of the project's files that an output names, if it does not show them itself.
pub fn shown(context: &ToolContext, output: &str) -> Option<String> {
    let mut found: Vec<String> = Vec::new();
    for (path, number, _) in output.lines().flat_map(places) {
        if found.len() == MAX_LINES {
            break;
        }
        let Some((path, line)) = line_of(context, path, number) else {
            continue;
        };
        let name = paths::display(&context.root, &path);
        let entry = format!("{name}:{number}: {}", clip(line.trim(), LINE_BYTES));
        if !output.contains(line.trim()) && !found.contains(&entry) {
            found.push(entry);
        }
    }
    (!found.is_empty()).then(|| {
        format!(
            "\n[These are the lines that the output names:]\n{}",
            found.join("\n")
        )
    })
}

/// The places in code of the project that an output names, in its order.
pub fn in_project(context: &ToolContext, output: &str) -> impl Iterator<Item = Named> {
    let places = output.lines().flat_map(places);
    places.filter_map(|(path, number, column)| {
        let (path, text) = line_of(context, path, number)?;
        Some(Named {
            path,
            number,
            column,
            text,
        })
    })
}

/// A line of the project that an output names.
pub struct Named {
    pub path: PathBuf,
    pub number: usize,
    /// Counts from 1, and is 0 if the output does not say it.
    pub column: usize,
    pub text: String,
}

/// The files with line numbers, and columns or 0, in a line of an output: `a.js:3:5`, `a.ts(3,5)` or `File "a.py", line 3`.
fn places(line: &str) -> Vec<(&str, usize, usize)> {
    const PYTHON: &str = "\", line ";
    let mut places = Vec::new();
    for (at, sign) in line.match_indices([':', '(']) {
        let start = line[..at]
            .rfind(|c: char| c.is_whitespace() || "\"'`()<>[],;=|".contains(c))
            .map_or(0, |i| {
                i + line[i..].chars().next().map_or(1, char::len_utf8)
            });
        let rest = &line[at + sign.len()..];
        places.extend(number(rest).map(|line_number| {
            let rest = rest.trim_start_matches(|c: char| c.is_ascii_digit());
            let column = rest.strip_prefix([':', ',']).and_then(number);
            (&line[start..at], line_number, column.unwrap_or(0))
        }));
    }
    if let Some((before, rest)) = line.split_once(PYTHON) {
        let path = before.rsplit('"').next().unwrap_or_default();
        places.extend(number(rest).map(|number| (path, number, 0)));
    }
    places.retain(|(path, number, _)| path.contains('.') && *number > 0);
    places
}

fn number(text: &str) -> Option<usize> {
    let end = text
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(text.len());
    text[..end].parse().ok()
}

/// The path of a file in the project, and one of its lines.
fn line_of(context: &ToolContext, path: &str, number: usize) -> Option<(PathBuf, String)> {
    let path = path.strip_prefix("file://").unwrap_or(path);
    // On Windows, one more stands before the letter of the drive.
    let path = match path.strip_prefix('/') {
        Some(rest) if rest.get(1..2) == Some(":") => rest,
        _ => path,
    };
    // A path that does not exist, or that is outside, says nothing here.
    let path = paths::canonical(&context.root.join(path)).ok()?;
    let inside = path.strip_prefix(&context.root).ok()?;
    if inside.iter().any(is_skipped) {
        return None;
    }
    let meta = path.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let line = text.lines().nth(number - 1)?;
    let is_code = line.chars().any(char::is_alphanumeric);
    is_code.then(|| (path.clone(), line.into()))
}

fn is_skipped(part: &std::ffi::OsStr) -> bool {
    let part = part.to_string_lossy();
    part.starts_with('.') || OF_OTHERS.contains(&&*part)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{shell::RunCommand, testing::Project};

    #[test]
    fn places_are_read_in_the_forms_of_different_tools() {
        for (line, expected) in [
            (
                "  at a (file:///p/a.test.js:13:10)",
                ("file:///p/a.test.js", 13, 10),
            ),
            ("  location: '/p/a.js:5:1'", ("/p/a.js", 5, 1)),
            ("src/a.ts(3,5): error TS1005", ("src/a.ts", 3, 5)),
            ("  --> src/a.rs:7:9", ("src/a.rs", 7, 9)),
            ("C:\\p\\a.cs:4: error", ("C:\\p\\a.cs", 4, 0)),
            ("  File \"/p/a.py\", line 12, in f", ("/p/a.py", 12, 0)),
        ] {
            assert!(places(line).contains(&expected), "{line}");
        }
        assert!(places("at 12:30:05 (3 tests)").is_empty());
    }

    #[test]
    fn only_lines_of_the_project_that_are_not_shown_yet_are_added() {
        let test = "one\nassert(b)\n}\nfour()\n";
        let project = Project::new(&[
            ("test/a.js", test),
            ("node_modules/x.js", test),
            (".env", "KEY=1\n"),
        ]);
        let shown = |output: &str| shown(&project.context, output);
        let absolute = project.context.root.join("test/a.js");
        let output = format!(
            "failed at {}:2:4\nand test/a.js:2, test/a.js:4",
            absolute.display()
        );
        let text = shown(&output).unwrap().replace('\\', "/");
        assert!(
            text.ends_with("names:]\ntest/a.js:2: assert(b)\ntest/a.js:4: four()"),
            "{text}"
        );
        for output in [
            "test/a.js:2: assert(b) failed",
            "test/a.js:3",
            "test/a.js:99",
            "node_modules/x.js:1",
            ".env:1",
            "../other/a.js:1",
        ] {
            assert_eq!(shown(output), None, "{output}");
        }
    }

    #[tokio::test]
    async fn a_failed_command_shows_them() {
        let project = Project::new(&[("a.js", "one\nassert(b)\n")]);
        let tool = RunCommand::new(&project.context.shell, None);
        let run = async |command: &str| {
            let input = json!({"command": command, "timeout_seconds": 120});
            project.call(&tool, input).await.text
        };
        assert!(
            run("echo a.js:2:1; exit 1")
                .await
                .contains("a.js:2: assert(b)")
        );
        assert!(!run("echo a.js:2:1").await.contains("assert(b)"));
    }
}

//! Runs a failed command once more, step by step, and shows which lines of the project ran, with the values that
//! they read. A small model works out in its head what code does, and there reads `360` as the 3600 that it
//! expects. It does not argue with a value.

use std::{collections::HashMap, ffi::OsString, fmt::Write as _, iter, path::Path, time::Duration};

use base64::{Engine as _, prelude::BASE64_STANDARD};
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::{
    ToolContext, aside, clip,
    imports::body,
    named_lines::{self, Named},
    paths,
};

const START: &str = include_str!("steps/start.mjs");
const FOLLOW: &str = include_str!("steps/follow.mjs");
const FOLLOW_PYTHON: &str = include_str!("steps/follow.py");
/// The file with what was seen.
const STEPS: &str = "steps.jsonl";
/// Python runs a module of this name before each program.
const FIRST_MODULE: &str = "sitecustomize.py";
/// How many of the places that a failure names are followed.
const MAX_PLACES: usize = 8;
/// How many steps are shown. A longer row of them shows its start and, because it is closer to the failure, more
/// of its end.
const MAX_LINES: usize = 30;
const FIRST_LINES: usize = 6;
const LINE_BYTES: usize = 320;

/// One line of the project that ran.
#[derive(Deserialize)]
struct Step {
    /// Counts how often one of the places was reached.
    run: usize,
    from: Place,
    path: String,
    line: usize,
    text: String,
    values: Vec<(String, String)>,
}

#[derive(Serialize, Deserialize, PartialEq, Clone)]
struct Place {
    path: String,
    line: usize,
    /// Where the statement starts in the line, counted from 0.
    column: usize,
    /// The line itself.
    text: String,
    /// Whether it is the start of the function to follow, and not a line that calls one.
    inside: bool,
}

/// Follows a command that failed with this output, from the lines of the project that the output names. `None` if
/// they call no other code of the project, or if the program is not one of Node or Python.
pub async fn follow(
    context: &ToolContext,
    command: &str,
    output: &str,
    timeout: Duration,
    cancel: CancellationToken,
) -> Option<String> {
    let mut places: Vec<Place> = Vec::new();
    for named in named_lines::in_project(context, output) {
        let place = Place {
            path: named.path.to_str()?.to_owned(),
            line: named.number,
            column: start_of_statement(&named),
            text: named.text.trim().to_owned(),
            inside: false,
        };
        if is_followed(&named.path) && !places.contains(&place) {
            places.push(place);
        }
    }
    places.truncate(MAX_PLACES);
    if places.is_empty() {
        return None;
    }
    let steps = run(context, (command, None), &places, timeout, cancel).await?;
    described(&context.root, &places, &steps)
}

/// Follows a program into a function of the project that it calls, and returns the lines that ran there.
pub async fn follow_into(
    context: &ToolContext,
    (command, input): (&str, String),
    (path, name): (&Path, &str),
    timeout: Duration,
    cancel: CancellationToken,
) -> Option<String> {
    let content = std::fs::read(path).ok()?;
    let start = body::start_of(path, &content, name).filter(|_| is_followed(path))?;
    let places = [Place {
        path: path.to_str()?.to_owned(),
        line: start.line,
        column: start.column,
        text: String::new(),
        inside: true,
    }];
    let steps = run(context, (command, Some(input)), &places, timeout, cancel).await?;
    Some(lines_from(&context.root, &places[0], &steps)?.join("\n"))
}

/// Runs a command and returns the steps that begin at the places.
async fn run(
    context: &ToolContext,
    (command, input): (&str, Option<String>),
    places: &[Place],
    timeout: Duration,
    cancel: CancellationToken,
) -> Option<Vec<Step>> {
    // Without it, the model only does not hear this.
    let folder = context.shared_folder("steps-").ok()?;
    std::fs::write(folder.path().join(FIRST_MODULE), FOLLOW_PYTHON).ok()?;
    // Commands can see the temporary folder in another place.
    let shown = match &context.sandbox {
        Some(sandbox) => sandbox.shown(folder.path()),
        None => folder.path().to_owned(),
    };
    let work = json!({
        "worker": as_url(FOLLOW),
        "root": context.root,
        "places": places,
        "out": shown.join(STEPS),
    });
    // What the person has there is still needed.
    let modules = std::env::var_os("PYTHONPATH").unwrap_or_default();
    let modules = std::env::split_paths(&modules).filter(|path| !path.as_os_str().is_empty());
    let modules = std::env::join_paths(iter::once(shown).chain(modules)).ok()?;
    let env: [(&str, OsString); 3] = [
        ("PYTHONPATH", modules),
        ("PONY_STEPS", work.to_string().into()),
        ("NODE_OPTIONS", format!("--import={}", as_url(START)).into()),
    ];
    let running = aside::run(context, command, input, &env, timeout, cancel).await;
    // What was written until then says enough if it did not end.
    let _ended = running.ok()?.await;
    let steps = std::fs::read_to_string(folder.path().join(STEPS)).ok()?;
    let steps = steps.lines();
    Some(
        steps
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect(),
    )
}

/// A line such as `test("adds", () => assert.equal(add(1, 2), 3));` runs twice, and the failure is in its end.
fn start_of_statement(named: &Named) -> usize {
    let before = named.text.get(..named.column.saturating_sub(1));
    before
        .and_then(|before| before.rfind("=>"))
        .map_or(0, |arrow| arrow + "=>".len())
}

fn as_url(script: &str) -> String {
    format!(
        "data:text/javascript;base64,{}",
        BASE64_STANDARD.encode(script)
    )
}

fn is_followed(path: &Path) -> bool {
    let ending = path.extension().unwrap_or_default();
    ["js", "mjs", "cjs", "ts", "mts", "cts", "py"]
        .iter()
        .any(|known| ending == *known)
}

fn described(root: &Path, places: &[Place], steps: &[Step]) -> Option<String> {
    let mut sections = Vec::new();
    let mut room = MAX_LINES;
    for place in places {
        let Some(lines) = lines_from(root, place, steps) else {
            continue;
        };
        // One that is not whole would hide its end, and there is always one.
        if lines.len() > room {
            break;
        }
        room -= lines.len();
        let name = paths::display(root, Path::new(&place.path));
        let text = clip(&place.text, LINE_BYTES);
        sections.push(format!(
            "{name}:{}: {text}\n{}",
            place.line,
            lines.join("\n")
        ));
    }
    (!sections.is_empty()).then(|| {
        format!(
            "Pony ran this again, step by step. These lines ran, with the real values that they read:\n\n{}",
            sections.join("\n\n")
        )
    })
}

/// The lines that ran because of a place.
fn lines_from(root: &Path, place: &Place, steps: &[Step]) -> Option<Vec<String>> {
    // A line that runs several times fails the last time.
    let run = steps.iter().rfind(|step| step.from == *place)?.run;
    let mut lines = Vec::new();
    let mut before: HashMap<(&str, usize), &[(String, String)]> = HashMap::new();
    let mut file = "";
    for step in steps.iter().filter(|step| step.run == run) {
        let last = before.insert((&step.path, step.line), &step.values);
        if step.values.is_empty() || last == Some(&step.values) {
            continue;
        }
        let mut line = String::new();
        if step.path != file {
            file = &step.path;
            line = format!("{}\n", paths::display(root, Path::new(file)));
        }
        let mut entry = format!("{}: {}  ->", step.line, clip(&step.text, LINE_BYTES / 2));
        for (i, (name, value)) in step.values.iter().enumerate() {
            let comma = if i > 0 { "," } else { "" };
            // Writing to a string cannot fail.
            let _ = write!(entry, "{comma} {name} = {value}");
        }
        line.push_str(&clip(&entry, LINE_BYTES));
        lines.push(line);
    }
    if lines.len() > MAX_LINES {
        // The note about it takes a line too.
        let left_out = lines.len() - MAX_LINES + 1;
        let gap = format!("[{left_out} steps left out]");
        lines.splice(FIRST_LINES..FIRST_LINES + left_out, [gap]);
    }
    (!lines.is_empty()).then_some(lines)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    const CODE: &str = "const UNITS = { m: 60, h: 360 };\n\
                        export function seconds(text) {\n  \
                          let total = 0;\n  \
                          for (const [, count, unit] of text.matchAll(/(\\d+)([mh])/g)) {\n    \
                            total += Number(count) * UNITS[unit];\n  \
                          }\n  \
                          return total;\n\
                        }\n";
    const TEST: &str = "import assert from 'node:assert';\nimport test from 'node:test';\n\
                        import { seconds } from './code.mjs';\n\
                        test('reads', () => {\n  assert.equal(seconds('2m'), 120);\n  \
                        assert.equal(seconds('1h30m'), 5400);\n});\n";

    async fn followed(command: &str, output: &str) -> Option<String> {
        let project = Project::new(&[("code.mjs", CODE), ("code.test.mjs", TEST)]);
        let timeout = Duration::from_secs(60);
        let cancel = CancellationToken::new();
        follow(&project.context, command, output, timeout, cancel).await
    }

    #[tokio::test]
    async fn the_values_of_the_failed_call_are_shown() {
        let output = "location: 'code.test.mjs:4:1'\n at (code.test.mjs:6:10)";
        let text = followed("node --test", output).await.unwrap();
        let expected = "Pony ran this again, step by step. These lines ran, with the real values that they \
            read:\n\ncode.test.mjs:6: assert.equal(seconds('1h30m'), 5400);\n\
            code.mjs\n\
            4: for (const [, count, unit] of text.matchAll(/(\\d+)([mh])/g)) {  -> text = \"1h30m\"\n\
            5: total += Number(count) * UNITS[unit];  -> total = 0, count = \"1\", unit = \"h\", UNITS[unit] = 360\n\
            5: total += Number(count) * UNITS[unit];  -> total = 360, count = \"30\", unit = \"m\", UNITS[unit] = 60\n\
            7: return total;  -> total = 2160";
        assert_eq!(text, expected);
    }

    #[tokio::test]
    async fn a_program_of_python_is_followed_too() {
        const CODE: &str = "UNITS = {'m': 60, 'h': 360}\n\n\
                            def seconds(count, unit):\n    \
                                total = 0\n    \
                                total += count * UNITS[unit]\n    \
                                return total\n";
        const TEST: &str = "import unittest\nfrom code_of import seconds\n\n\
                            class Test(unittest.TestCase):\n    \
                                def test_reads(self):\n        \
                                    self.assertEqual(seconds(2, 'm'), 120)\n        \
                                    self.assertEqual(seconds(1, 'h'), 3600)\n";
        let project = Project::new(&[("code_of.py", CODE), ("test_code.py", TEST)]);
        let output = "  File \"test_code.py\", line 7, in test_reads";
        // Windows has no `python3`.
        let command = "python -m unittest || python3 -m unittest";
        let command = match project.context.shell.kind {
            crate::ShellKind::Posix => command,
            crate::ShellKind::PowerShell => "python -m unittest",
        };
        let timeout = Duration::from_secs(60);
        let cancel = CancellationToken::new();
        let text = follow(&project.context, command, output, timeout, cancel).await;
        let text = text.unwrap();
        let expected = "code_of.py\n\
            5: total += count * UNITS[unit]  -> total = 0, count = 1, UNITS[unit] = 360, unit = 'h'\n\
            6: return total  -> total = 360";
        assert!(text.ends_with(expected), "{text}");
    }

    #[tokio::test]
    async fn each_call_in_a_long_line_shows_what_it_gives() {
        let code = "export function price(value) {\n  \
                    return value.toFixed(2).replace(/\\B(?=(\\d{3})+\\.)/g, ',') + ' €';\n}\n\
                    export const next = (list) => String(list.push(1)).padStart(2, '0');\n";
        let test =
            "import { price, next } from './code.mjs';\nif (price(1234.5) + next([])) throw 1;\n";
        let project = Project::new(&[("code.mjs", code), ("test.mjs", test)]);
        let follow = |command: &'static str, output: &'static str| {
            let timeout = Duration::from_secs(60);
            follow(
                &project.context,
                command,
                output,
                timeout,
                CancellationToken::new(),
            )
        };
        let text = follow("node test.mjs", "test.mjs:2").await.unwrap();
        // `push` would change the list, so it is not tried.
        let expected = "code.mjs\n2: return value.toFixed(2).replace(/\\B(?=(\\d{3})+\\.)/g, ',') + ' €';  -> \
                        value = 1234.5, value.toFixed(2) = \"1234.50\", \
                        .replace(/\\B(?=(\\d{3})+\\.)/g, ',') = \"1,234.50\"\n\
                        4: export const next = (list) => String(list.push(1)).padStart(2, '0');  -> list = []\n\
                        4: export const next = (list) => String(list.push(1)).padStart(2, '0');  -> list = [1]";
        assert!(text.ends_with(expected), "{text}");
    }

    #[tokio::test]
    async fn calls_of_python_itself_show_what_they_give() {
        let code = "def price(value, parts):\n    \
                    text = str(round(value, 1)).replace('.', ',').rjust(8)\n    \
                    return text + str(parts.pop())\n";
        let test = "from code_of import price\nassert price(1234.56, [1, 2]) == ''\n";
        let project = Project::new(&[("code_of.py", code), ("try_it.py", test)]);
        let command = match project.context.shell.kind {
            crate::ShellKind::Posix => "python try_it.py || python3 try_it.py",
            crate::ShellKind::PowerShell => "python try_it.py",
        };
        let output = "  File \"try_it.py\", line 2";
        let (timeout, cancel) = (Duration::from_secs(60), CancellationToken::new());
        let text = follow(&project.context, command, output, timeout, cancel).await;
        let text = text.unwrap();
        let expected = "  -> value = 1234.56, round(value, 1) = 1234.6, str(round(value, 1)) = '1234.6', \
                        .replace('.', ',') = '1234,6', .rjust(8) = '  1234,6'\n\
                        3: return text + str(parts.pop())  -> text = '  1234,6', parts = [1, 2]";
        assert!(text.ends_with(expected), "{text}");
    }

    #[tokio::test]
    async fn nothing_is_shown_without_a_call_into_the_project() {
        assert_eq!(
            followed("node --test", "at (code.test.mjs:1:1)").await,
            None
        );
        assert_eq!(followed("node --test", "failed").await, None);
        assert_eq!(followed("exit 1", "at (code.test.mjs:6:1)").await, None);
    }

    #[test]
    fn many_steps_keep_the_end() {
        let place = Place {
            path: "/p/a.test.js".into(),
            line: 1,
            column: 0,
            text: "assert(f())".into(),
            inside: false,
        };
        let steps: Vec<Step> = (0..100)
            .map(|i| Step {
                run: 1,
                from: place.clone(),
                path: "/p/a.js".into(),
                line: 2,
                text: "f(i)".into(),
                values: vec![("i".into(), i.to_string())],
            })
            .collect();
        let text = described(Path::new("/p"), &[place], &steps).unwrap();
        assert!(
            text.contains("i = 5\n[71 steps left out]\n2: f(i)  -> i = 77\n"),
            "{text}"
        );
        assert!(text.ends_with("i = 99"), "{text}");
    }
}

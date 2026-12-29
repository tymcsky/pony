use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};
use similar::TextDiff;

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, imports::moved_out, missing,
    parse, paths,
};

pub use gone::Replaced;
pub use taken_out::Former;

pub mod copied;
mod gone;
mod heading;
mod ignored;
mod last_brackets;
mod left;
mod line_breaks;
mod lost_signs;
mod merge;
pub mod mistakes;
mod nearly;
mod no_old_text;
mod own_function;
mod same;
pub mod several;
mod split_off;
mod taken_out;
mod unused;

/// How many lines around a change its result shows, and how many in all.
const SHOWN_AROUND: usize = 2;
const MAX_SHOWN: usize = 30;

pub struct EditFile;
pub struct WriteFile;

#[derive(Deserialize)]
struct EditInput {
    /// Small models forget it at times.
    #[serde(default)]
    path: Option<String>,
    old_text: String,
    new_text: String,
    #[serde(default)]
    replace_all: bool,
}

#[derive(Deserialize)]
struct WriteInput {
    path: String,
    content: String,
}

/// A change that has been worked out but not saved.
struct Change {
    path: PathBuf,
    /// The file as it was when the change was worked out. `None` if there was no file.
    before: Option<Vec<u8>>,
    after: Vec<u8>,
    /// Whether the model saw the file as it was before. `Some(false)` means that somebody else changed it
    /// since then, and `None` that the model never read it.
    seen: Option<bool>,
    /// Whether the new content got the line ends that the file had.
    kept_line_ends: bool,
    /// What Pony corrected in it, for the model.
    corrected: Option<String>,
}

impl Change {
    fn new(path: PathBuf, before: Option<Vec<u8>>, after: Vec<u8>) -> Self {
        Change {
            path,
            before,
            after,
            seen: Some(true),
            kept_line_ends: false,
            corrected: None,
        }
    }
}

impl Tool for EditFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "edit_file".into(),
            description:
                "Replaces text in a file. old_text must match the file exactly, including \
                 indentation, and must occur once unless replace_all is set. Read the file or \
                 search in it first, and leave out the line numbers that read_file adds."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Relative to the project folder, or absolute"},
                    "old_text": {"type": "string"},
                    "new_text": {"type": "string"},
                    "replace_all": {"type": "boolean", "description": "Replace every occurrence"},
                },
                "required": ["path", "old_text", "new_text"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: EditInput = parse(input)?;
        let (path, name) = match &input.path {
            Some(name) => (context.resolve(name)?, name.clone()),
            None => {
                let found = (!input.old_text.trim().is_empty())
                    .then(|| context.only_file_with(&input.old_text))
                    .flatten();
                let path = found.ok_or("Nothing was changed: path is missing.")?;
                let name = paths::display(&context.root, &path);
                (path, name)
            }
        };
        let before = existing(&path, &name)?;
        let is_empty = before.as_ref().is_none_or(|before| before.is_empty());
        if is_empty && input.old_text.trim().is_empty() && !input.new_text.is_empty() {
            // Nothing becomes something, so this is what write_file does.
            return WriteFile.prepare(json!({"path": path, "content": input.new_text}), context);
        }
        let elsewhere = match before {
            Some(_) => None,
            None => missing::same_name(context, &path),
        };
        if before.is_none()
            && elsewhere.is_none()
            && split_off::is_part_of_another(context, &input.new_text)
        {
            return WriteFile.prepare(json!({"path": path, "content": input.new_text}), context);
        }
        let before = before.ok_or_else(|| {
            let instead = elsewhere.unwrap_or_else(|| "Use write_file for a new file.".into());
            format!("{name} does not exist. {instead}")
        })?;
        let text =
            std::str::from_utf8(&before).map_err(|_| format!("{name} is not UTF-8 text."))?;
        if input.old_text.is_empty() {
            return match no_old_text::meaning(text, &input.new_text, &name) {
                no_old_text::Meaning::WholeFile => {
                    WriteFile.prepare(json!({"path": path, "content": input.new_text}), context)
                }
                no_old_text::Meaning::Unclear(why) => {
                    let open = mistakes::open(context, &path, &before);
                    let left = open
                        .map(|open| format!("\n{open}"))
                        .or_else(|| copied::next_step(context, &path));
                    Err(why + &left.unwrap_or_default())
                }
            };
        }
        let seen = context.was_seen(&path, &before);
        if seen != Some(true) && !knows_place(text, &input, seen.is_some()) {
            check_seen(context, &path, &before, &name)?;
        }
        let after = replace(text, &input).or_else(|error| {
            let is_broken = context.broken.lock().unwrap().contains(&path);
            let mut replaced = context.replaced.lock().unwrap();
            match replaced.get_mut(&path) {
                Some(replaced) => {
                    let texts = (&*input.old_text, &*input.new_text);
                    let again = |before: &str| replace(before, &input);
                    let after = replaced.instead(&path, text, texts, is_broken, again);
                    after.map_err(|why| error + why)
                }
                None => Err(error),
            }
        });
        let is_same = input.old_text == input.new_text;
        let after = after.or_else(|error| {
            // The same change again, so it is time to correct what is wrong with it.
            let new = input.new_text.trim();
            let is_there = !new.is_empty() && text.contains(new);
            if is_there && mistakes::correct(context, &path, Some(&before), &before).is_some() {
                return Ok(text.to_owned());
            }
            Err(match mistakes::open(context, &path, &before) {
                Some(open) => format!("{error}\n{open}"),
                None if is_same => same::answer(context, &name),
                None => error,
            })
        })?;
        let mut change = Change::new(path, Some(before), after.into_bytes());
        change.seen = seen;
        Ok(prepared(context, change))
    }
}

impl Tool for WriteFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "write_file".into(),
            description: "Creates a file, or replaces all of its content. Missing folders are \
                 created. An existing file must be read first. Prefer edit_file for small changes."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Relative to the project folder, or absolute"},
                    "content": {"type": "string"},
                },
                "required": ["path", "content"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        if input.get("content").is_none()
            && let Some(new) = input.get("new_text")
        {
            // Small models mix up the two tools.
            let old = input.get("old_text").cloned().unwrap_or_else(|| "".into());
            let edit = json!({"path": input.get("path"), "old_text": old, "new_text": new});
            return EditFile.prepare(edit, context);
        }
        let input: WriteInput = parse(input)?;
        let path = context.resolve(&input.path)?;
        let before = existing(&path, &input.path)?;
        if let Some(before) = &before {
            check_seen(context, &path, before, &input.path)?;
        }
        let windows = before
            .as_deref()
            .and_then(|b| windows_line_ends(b, &input.content));
        let kept_line_ends = windows.is_some();
        let after = windows.unwrap_or(input.content).into_bytes();
        let mut change = Change::new(path, before, after);
        change.kept_line_ends = kept_line_ends;
        Ok(prepared(context, change))
    }
}

fn existing(path: &Path, name: &str) -> Result<Option<Vec<u8>>, String> {
    match fs::metadata(path) {
        Ok(meta) if !meta.is_file() => return Err(format!("{name} is not a regular file.")),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Cannot open {name}: {error}")),
    }
    let bytes = fs::read(path).map_err(|error| format!("Cannot read {name}: {error}"))?;
    Ok(Some(bytes))
}

fn check_seen(ctx: &ToolContext, path: &Path, bytes: &[u8], name: &str) -> Result<(), String> {
    match ctx.was_seen(path, bytes) {
        Some(true) => Ok(()),
        Some(false) => Err(format!(
            "Nothing was written: {name} changed since you read it. Read it again, then repeat this."
        )),
        None => Err(format!(
            "Nothing was written: read {name} before you change it, then repeat this."
        )),
    }
}

/// Whether the model must have seen the place that it wants to change, for example in a search: the text
/// is there exactly, and it is clear which place is meant. Then it does not matter that the model has not
/// read the file, or that somebody changed another place in it.
fn knows_place(text: &str, input: &EditInput, has_read: bool) -> bool {
    /// In a file that was never read, a shorter text can be right by accident.
    const MIN_LETTERS: usize = 4;
    let old = adapted(text, input, &input.old_text);
    let letters = old.chars().filter(|c| c.is_alphanumeric()).count();
    if old.is_empty() || (!has_read && letters < MIN_LETTERS) {
        return false;
    }
    match text.matches(&old).count() {
        0 => false,
        1 => true,
        _ => input.replace_all,
    }
}

/// New content for a file that has Windows line ends everywhere, if the model wrote others. `None` if the
/// content can stay as it is.
fn windows_line_ends(before: &[u8], content: &str) -> Option<String> {
    let before = std::str::from_utf8(before).ok()?;
    let windows = before.matches("\r\n").count();
    let is_windows = windows > 0 && windows == before.matches('\n').count();
    let differs = content.contains('\n') && !content.contains('\r');
    (is_windows && differs).then(|| content.replace('\n', "\r\n"))
}

/// A part of the input with the line ends of the file. The model writes \n. In a file with Windows line
/// ends, match and write \r\n instead.
fn adapted(text: &str, input: &EditInput, part: &str) -> String {
    match text.contains("\r\n") && !input.old_text.contains('\r') {
        true => part.replace("\r\n", "\n").replace('\n', "\r\n"),
        false => part.to_owned(),
    }
}

fn replace(text: &str, input: &EditInput) -> Result<String, String> {
    let old = adapted(text, input, &input.old_text);
    let new = adapted(text, input, &input.new_text);
    if old == new {
        return Err("old_text and new_text are the same.".into());
    }
    match text.matches(&old).count() {
        0 => nearly::replace(text, &old, &new),
        1 => Ok(text.replacen(&old, &new, 1)),
        _ if input.replace_all => Ok(text.replace(&old, &new)),
        n => Err(format!(
            "old_text occurs {n} times. Add lines around it to make it unique, or set replace_all."
        )),
    }
}

fn prepared(context: &ToolContext, mut change: Change) -> Prepared {
    // Here, so that the person sees it before it is done.
    if let Some(correction) = mistakes::correct(
        context,
        &change.path,
        change.before.as_deref(),
        &change.after,
    ) {
        // The result of a change shows it anyway.
        let shown = change.before.is_none().then(|| {
            let lines = changed_lines(&change.after, &correction.content);
            format!("The corrected lines:\n{lines}")
        });
        change.after = correction.content;
        change.corrected = Some(correction.note + &shown.unwrap_or_default());
    }
    let name = paths::display(&context.root, &change.path);
    let is_new = change.before.is_none();
    let old = String::from_utf8_lossy(change.before.as_deref().unwrap_or_default());
    let new = String::from_utf8_lossy(&change.after);
    let diff = diff(&name, is_new, &old, &new);
    let verb = if is_new { "Create" } else { "Edit" };
    Prepared {
        access: Access::Write(change.path.clone()),
        title: format!("{verb} {name}"),
        diff: Some(diff),
        action: Box::new(change),
    }
}

fn diff(name: &str, is_new: bool, before: &str, after: &str) -> String {
    TextDiff::from_lines(before, after)
        .unified_diff()
        .context_radius(3)
        .header(if is_new { "/dev/null" } else { name }, name)
        .to_string()
}

impl Change {
    fn moved_out(&self, context: &ToolContext, before: &[u8]) -> Option<String> {
        // What the model just made itself had nobody who could rely on it.
        let is_new = context.made.lock().unwrap().contains(&self.path);
        let note = || moved_out::note(&context.root, &self.path, before, &self.after);
        (!is_new).then(note).flatten()
    }
}

#[async_trait]
impl Action for Change {
    async fn run(self: Box<Self>, context: &ToolContext, _: Running) -> ToolOutput {
        let name = paths::display(&context.root, &self.path);
        // The user may have taken a while to approve the change.
        match existing(&self.path, &name) {
            Ok(now) if now == self.before => {}
            Ok(_) => return ToolOutput::error(format!("{name} changed meanwhile. Read it again.")),
            Err(message) => return ToolOutput::error(message),
        }
        if let Err(error) = save(&self.path, &self.after) {
            return ToolOutput::error(format!("Cannot write {name}: {error}"));
        }
        let verb = match self.before {
            Some(_) => "Changed",
            None => "Created",
        };
        let mut result = format!("{verb} {name}.");
        if self.before.as_ref() == Some(&self.after) {
            let next = copied::next_step(context, &self.path).unwrap_or_default();
            result =
                format!("{name} already had exactly this content, so nothing changed.{next}\n");
        } else if let Some(before) = &self.before {
            let shown = changed_lines(before, &self.after);
            result.push_str(&format!(
                " This is how it looks now, so there is no need to read it again:\n{shown}"
            ));
            result.push_str(&heading::note(&self.path, &self.after, &shown).unwrap_or_default());
            // All would say that a name is gone, and the first ones know if that is a problem.
            let note = left::note(context, &self.path, before, &self.after)
                .await
                .or_else(|| self.moved_out(context, before))
                .or_else(|| unused::note(&self.path, before, &self.after))
                .or_else(|| gone::note(&self.path, before, &self.after));
            result.push_str(&note.unwrap_or_default());
        } else {
            let note = copied::note(context, &self.path, &self.after).await;
            result.push_str(&note.unwrap_or_default());
        }
        let before = self.before.as_deref();
        if !context.tries_values() {
            result.push_str(&ignored::note(&self.path, before, &self.after).unwrap_or_default());
        }
        result.push_str(self.corrected.as_deref().unwrap_or_default());
        if let Some(errors) = mistakes::note(context, &self.path, before, &self.after) {
            result.push('\n');
            result.push_str(&errors);
        }
        if self.kept_line_ends {
            result.push_str(" It keeps its Windows line ends.");
        }
        match self.seen {
            Some(true) => context.mark_written(&self.path, self.after, self.before.is_none()),
            Some(false) => result.push_str(
                "[Somebody else also changed this file since you read it. Read it again if the rest \
                 matters for what you do.]\n",
            ),
            // The rest of the file is still unknown to the model, so it cannot replace all of it.
            None => {}
        }
        ToolOutput::ok(result)
    }
}

/// The lines that changed and a few around them, with their numbers.
pub fn changed_lines(before: &[u8], after: &[u8]) -> String {
    let (before, after) = (
        String::from_utf8_lossy(before),
        String::from_utf8_lossy(after),
    );
    let (old, new): (Vec<_>, Vec<_>) = (before.lines().collect(), after.lines().collect());
    let same =
        |pairs: &mut dyn Iterator<Item = (&&str, &&str)>| pairs.take_while(|(a, b)| a == b).count();
    let start = same(&mut old.iter().zip(&new));
    let most = old.len().min(new.len()) - start;
    let end = new.len() - same(&mut old.iter().rev().zip(new.iter().rev())).min(most);
    numbered(&new, start, end)
}

/// Lines `start` to `end`, counted from 0, with a few around them.
fn numbered(lines: &[&str], start: usize, end: usize) -> String {
    let start = start.saturating_sub(SHOWN_AROUND);
    let end = (end + SHOWN_AROUND).min(lines.len());
    let mut text = String::new();
    for (index, line) in lines
        .iter()
        .enumerate()
        .take(end)
        .skip(start)
        .take(MAX_SHOWN)
    {
        let line: String = line.chars().take(400).collect();
        text.push_str(&format!("{}\t{line}\n", index + 1));
    }
    if end.saturating_sub(start) > MAX_SHOWN {
        text.push_str(&format!("[and on to line {end}]\n"));
    }
    text
}

/// Writes through a temporary file, so that a crash cannot leave half a file.
fn save(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let folder = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    fs::create_dir_all(folder)?;
    let permissions = fs::metadata(path).map(|meta| meta.permissions()).ok();
    if permissions.as_ref().is_some_and(|p| p.readonly()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the file is read-only",
        ));
    }
    let mut builder = tempfile::Builder::new();
    builder.prefix(".pony-");
    // Without this the file would be private to the user, unlike files made by other programs.
    #[cfg(unix)]
    let builder = builder.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o666));
    let mut file = builder.tempfile_in(folder)?;
    file.write_all(bytes)?;
    if let Some(permissions) = permissions {
        file.as_file().set_permissions(permissions)?;
    }
    file.persist(path)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{read::ReadFile, testing::Project};

    async fn edit(project: &Project, old: &str, new: &str) -> ToolOutput {
        let input = json!({"path": "a.txt", "old_text": old, "new_text": new});
        project.call(&EditFile, input).await
    }

    #[tokio::test]
    async fn a_place_that_the_model_knows_can_be_changed_without_reading_the_file() {
        let project = Project::new(&[("a.txt", "user = getUser()\nprint(getUser)\n")]);
        assert!(edit(&project, "getUser", "findUser").await.is_error);
        let input = json!({"path": "a.txt", "old_text": "getUser", "new_text": "findUser", "replace_all": true});
        assert!(!project.call(&EditFile, input).await.is_error);
        assert!(
            !edit(&project, "user = findUser()", "user = 1")
                .await
                .is_error
        );
        assert_eq!(project.text("a.txt"), "user = 1\nprint(findUser)\n");
        // What is not exactly there shows that the model only guesses.
        assert!(
            edit(&project, "print( findUser )", "x")
                .await
                .text
                .contains("read a.txt")
        );
        let input = json!({"path": "a.txt", "content": "new"});
        assert!(project.call(&WriteFile, input).await.is_error);
    }

    #[tokio::test]
    async fn a_file_that_is_replaced_keeps_its_windows_line_ends() {
        for (before, content, after) in [
            ("a\r\nb\r\n", "a\nc\n", "a\r\nc\r\n"),
            ("a\r\nb\r\n", "a\r\nc\r\n", "a\r\nc\r\n"),
            ("a\nb\n", "a\nc\n", "a\nc\n"),
            // Nobody can say which ones a mixed file should have.
            ("a\r\nb\n", "a\nc\n", "a\nc\n"),
        ] {
            let project = Project::new(&[("a.txt", before)]);
            project.call(&ReadFile, json!({"path": "a.txt"})).await;
            let input = json!({"path": "a.txt", "content": content});
            let result = project.call(&WriteFile, input).await;
            assert_eq!(project.text("a.txt"), after);
            assert_eq!(
                result.text.contains("Windows"),
                before != content && after.contains('\r') && !content.contains('\r')
            );
        }
    }

    #[tokio::test]
    async fn the_result_names_a_new_syntax_error() {
        let project = Project::new(&[]);
        let write = async |text: &str| {
            let input = json!({"path": "a.py", "content": text});
            project.call(&WriteFile, input).await
        };
        let broken = write("def f(:\n    pass\n").await;
        assert!(!broken.is_error);
        assert!(broken.text.contains("syntax error"), "{}", broken.text);
        assert!(broken.text.contains("line 1:"), "{}", broken.text);
        assert!(!write("def f():\n    pass\n").await.text.contains("syntax"));
    }

    #[tokio::test]
    async fn a_file_must_be_read_before_it_is_changed() {
        let project = Project::new(&[("a.txt", "one\ntwo\n")]);
        assert!(edit(&project, "one", "1").await.is_error);
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        assert!(!edit(&project, "one", "1").await.is_error);
        // The agent's own change counts as seen, and someone else's does not.
        assert!(!edit(&project, "two", "2").await.is_error);
        assert_eq!(project.text("a.txt"), "1\n2\n");
        fs::write(project.dir.path().join("a.txt"), "0\n2\n2\n").unwrap();
        let unclear = edit(&project, "2", "two").await;
        assert!(unclear.text.contains("changed since"));
    }

    #[tokio::test]
    async fn a_change_somewhere_else_does_not_prevent_an_edit() {
        let project = Project::new(&[("a.txt", "one\ntwo\n")]);
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        fs::write(project.dir.path().join("a.txt"), "one\ntwo\nthree\n").unwrap();
        let output = edit(&project, "one\n", "1\n").await;
        assert!(!output.is_error && output.text.contains("Somebody else also changed"));
        assert_eq!(project.text("a.txt"), "1\ntwo\nthree\n");
        // The model still has not seen all of it, so it cannot replace all of it.
        let input = json!({"path": "a.txt", "content": "new"});
        let output = project.call(&WriteFile, input).await;
        assert!(output.is_error && output.text.contains("changed since"));
        // What it remembers wrongly is not guessed.
        assert!(edit(&project, " two \n", "2\n").await.is_error);
    }

    #[tokio::test]
    async fn a_missing_path_is_found_if_it_is_clear() {
        let project = Project::new(&[("a.txt", "one\nboth\n"), ("b.txt", "two\nboth\n")]);
        let input = |old: &str| json!({"old_text": old, "new_text": "new"});
        assert!(project.call(&EditFile, input("one")).await.is_error);
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        project.call(&ReadFile, json!({"path": "b.txt"})).await;
        let unclear = project.call(&EditFile, input("both")).await;
        assert!(unclear.text.contains("path is missing"));
        let output = project.call(&EditFile, input("two")).await;
        assert!(output.text.starts_with("Changed b.txt"), "{}", output.text);
        assert_eq!(project.text("b.txt"), "new\nboth\n");
    }

    #[tokio::test]
    async fn an_edit_must_match_once() {
        let project = Project::new(&[("a.txt", "x\nx\n")]);
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        assert!(edit(&project, "x", "y").await.text.contains("2 times"));
        assert!(edit(&project, "z", "y").await.text.contains("not found"));
        let input = json!({"path": "a.txt", "old_text": "x", "new_text": "y", "replace_all": true});
        project.call(&EditFile, input).await;
        assert_eq!(project.text("a.txt"), "y\ny\n");
    }

    #[tokio::test]
    async fn a_change_shows_its_surroundings() {
        let text: String = (1..=9).map(|n| format!("line {n}\n")).collect();
        let project = Project::new(&[("a.txt", &text)]);
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        let output = edit(&project, "line 5\n", "five\nand more\n").await.text;
        let shown: Vec<_> = output.lines().skip(1).collect();
        let expected = [
            "3\tline 3",
            "4\tline 4",
            "5\tfive",
            "6\tand more",
            "7\tline 6",
            "8\tline 7",
        ];
        assert_eq!(shown, expected);
        // Repeated lines must not confuse it.
        assert_eq!(changed_lines(b"a\na\n", b"a\na\na\n"), "1\ta\n2\ta\n3\ta\n");
        assert_eq!(changed_lines(b"a\n", b""), "");
    }

    #[tokio::test]
    async fn windows_line_ends_are_kept() {
        let project = Project::new(&[("a.txt", "one\r\ntwo\r\nthree\r\n")]);
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        edit(&project, "one\ntwo", "1\n2").await;
        assert_eq!(project.text("a.txt"), "1\r\n2\r\nthree\r\n");
    }

    #[tokio::test]
    async fn preparing_a_change_does_not_make_it() {
        let project = Project::new(&[]);
        let input = json!({"path": "new/b.txt", "content": "hello\n"});
        let prepared = WriteFile.prepare(input.clone(), &project.context).unwrap();
        assert!(prepared.diff.as_ref().unwrap().contains("+hello"));
        assert!(!project.dir.path().join("new").exists());
        project.call(&WriteFile, input).await;
        assert_eq!(project.text("new/b.txt"), "hello\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_executable_bit_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let project = Project::new(&[("a.txt", "one\n")]);
        let path = project.dir.path().join("a.txt");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        edit(&project, "one", "two").await;
        let mode = fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o755);
    }

    #[tokio::test]
    async fn the_two_tools_can_be_mixed_up() {
        let project = Project::new(&[("a.txt", "one\n"), ("empty.txt", "")]);
        let new = |path: &str| json!({"path": path, "old_text": "", "new_text": "two\n"});
        for path in ["b.txt", "empty.txt"] {
            project.call(&ReadFile, json!({"path": path})).await;
            let output = project.call(&EditFile, new(path)).await;
            assert!(!output.is_error, "{}", output.text);
            assert_eq!(project.text(path), "two\n");
        }
        let output = project.call(&WriteFile, new("c.txt")).await;
        assert!(!output.is_error, "{}", output.text);
        // The new text may belong next to what is there, so nothing of it may get lost.
        project.call(&ReadFile, json!({"path": "a.txt"})).await;
        assert!(project.call(&WriteFile, new("a.txt")).await.is_error);
        let edit = json!({"path": "a.txt", "old_text": "one", "new_text": "three"});
        project.call(&WriteFile, edit).await;
        assert_eq!(project.text("a.txt"), "three\n");
    }
}

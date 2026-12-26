//! Renames something in the whole project with one call. A small model needs a call for each place
//! otherwise, takes minutes for that, and forgets some.

use std::path::{Path, PathBuf};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, edit, parse, paths, search,
    syntax, word,
};

/// With more files, the name is probably a common word.
const MAX_FILES: usize = 200;
const MAX_LINES: usize = 40;
const MAX_LINE: usize = 160;
const MAX_LONGER: usize = 5;

pub struct Rename;

#[derive(Deserialize)]
struct Input {
    old_name: String,
    new_name: String,
    #[serde(default)]
    path: Option<String>,
}

struct Renaming {
    old: String,
    new: String,
    changes: Vec<Change>,
    /// Names that contain the old one, and that stay as they are.
    longer: Vec<String>,
    /// A file that had the new name before.
    taken: Option<PathBuf>,
}

struct Change {
    path: PathBuf,
    before: String,
    after: String,
}

impl Tool for Rename {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "rename".into(),
            description:
                "Renames a function, a variable, a class or another name in all files of the \
                 project at once, also in comments and documents. Only whole names count, so renaming \
                 get leaves getAll alone. Use this instead of an edit for each place, unless the same \
                 name also stands for something else."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "old_name": {"type": "string"},
                    "new_name": {"type": "string"},
                    "path": {
                        "type": "string",
                        "description": "Only in this file or folder. Leave it out for the whole project.",
                    },
                },
                "required": ["old_name", "new_name"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        let (old, new) = (input.old_name.trim(), input.new_name.trim());
        for name in [old, new] {
            if name.is_empty() || !name.chars().all(word::is_part) {
                return Err(format!(
                    "Nothing was renamed: \"{name}\" is not a single name. Use edit_file for other text."
                ));
            }
        }
        if old == new {
            return Err("Nothing was renamed: both names are the same.".into());
        }
        let base = match &input.path {
            Some(path) => paths::resolve(&context.root, path)?,
            None => context.root.clone(),
        };
        if !base.starts_with(&context.root) {
            return Err(
                "Nothing was renamed: this only works in the project. Use edit_file there.".into(),
            );
        }
        let renaming = Renaming::find(&base, old, new)?;
        if renaming.changes.is_empty() {
            return Err(format!(
                "No file of the project has {old} as a whole name.{}",
                renaming.longer_names()
            ));
        }
        let name = |path: &Path| paths::display(&context.root, path);
        let diffs = renaming.changes.iter().map(|change| {
            let name = name(&change.path);
            edit::diff(&name, false, &change.before, &change.after)
        });
        let count = renaming.changes.len();
        let files = if count == 1 { "file" } else { "files" };
        Ok(Prepared {
            access: Access::WriteAll(renaming.changes.iter().map(|c| c.path.clone()).collect()),
            title: format!("Rename {old} to {new} in {count} {files}"),
            diff: Some(diffs.collect()),
            action: Box::new(renaming),
        })
    }
}

impl Renaming {
    fn find(base: &Path, old: &str, new: &str) -> Result<Self, String> {
        let mut found = Renaming {
            old: old.into(),
            new: new.into(),
            changes: Vec::new(),
            longer: Vec::new(),
            taken: None,
        };
        for path in search::walk(base) {
            // Files with secrets need a permission of their own.
            let is_small = path
                .metadata()
                .is_ok_and(|meta| meta.len() <= syntax::MAX_BYTES as u64);
            if paths::is_sensitive(&path) || !is_small {
                continue;
            }
            // What cannot be read as text has no names either.
            let Ok(before) = std::fs::read_to_string(&path) else {
                continue;
            };
            if found.taken.is_none() && word::has(&before, new) {
                found.taken = Some(path.clone());
            }
            found.note_longer(&before);
            let after = word::replace(&before, old, new);
            if after != before {
                found.changes.push(Change {
                    path,
                    before,
                    after,
                });
            }
            if found.changes.len() > MAX_FILES {
                return Err(format!(
                    "Nothing was renamed: more than {MAX_FILES} files have {old}. Rename it in one folder at \
                     a time with path."
                ));
            }
        }
        Ok(found)
    }

    fn note_longer(&mut self, text: &str) {
        for name in text.split(|c| !word::is_part(c)) {
            let is_new = name.contains(&self.old) && name != self.old;
            if is_new && self.longer.len() < MAX_LONGER && !self.longer.iter().any(|n| n == name) {
                self.longer.push(name.to_owned());
            }
        }
    }

    fn longer_names(&self) -> String {
        match self.longer.is_empty() {
            true => String::new(),
            false => format!(
                " Longer names stay as they are: {}.",
                self.longer.join(", ")
            ),
        }
    }

    /// The lines that have the new name now.
    fn lines(&self, root: &Path) -> String {
        let lines = self.changes.iter().flat_map(|change| {
            let pairs = change.before.lines().zip(change.after.lines());
            let changed = (1..)
                .zip(pairs)
                .filter(|(_, (before, after))| before != after);
            changed.map(|(number, (_, after))| {
                let line: String = after.trim().chars().take(MAX_LINE).collect();
                format!("{}:{number}: {line}\n", paths::display(root, &change.path))
            })
        });
        let lines: Vec<String> = lines.collect();
        let mut text: String = lines.iter().take(MAX_LINES).map(String::as_str).collect();
        if lines.len() > MAX_LINES {
            text.push_str(&format!("[and {} more lines]\n", lines.len() - MAX_LINES));
        }
        text
    }
}

#[async_trait]
impl Action for Renaming {
    async fn run(self: Box<Self>, context: &ToolContext, _: Running) -> ToolOutput {
        let root = &context.root;
        // The user may have taken a while to approve it, and half a rename would be worse than none.
        for Change { path, before, .. } in &self.changes {
            if !std::fs::read(path).is_ok_and(|now| now == before.as_bytes()) {
                let name = paths::display(root, path);
                return ToolOutput::error(format!(
                    "Nothing was renamed: {name} changed meanwhile. Do it again."
                ));
            }
        }
        for (index, change) in self.changes.iter().enumerate() {
            if let Err(error) = edit::save(&change.path, change.after.as_bytes()) {
                return ToolOutput::error(format!(
                    "Cannot write {}: {error}. {index} of {} files were changed before that.",
                    paths::display(root, &change.path),
                    self.changes.len()
                ));
            }
        }
        let mut result = format!(
            "Renamed {} to {}. These lines changed, and no other line has the old name:\n{}",
            self.old,
            self.new,
            self.lines(root)
        );
        result.push_str(self.longer_names().trim_start());
        if let Some(path) = &self.taken {
            result.push_str(&format!(
                "\n[{} had the name {} before. If that is something else, both have the same name now.]",
                paths::display(root, path),
                self.new
            ));
        }
        for change in self.changes {
            let (before, after) = (change.before.into_bytes(), change.after.into_bytes());
            if let Some(errors) = edit::mistakes::note(context, &change.path, Some(&before), &after)
            {
                let name = paths::display(root, &change.path);
                result.push_str(&format!("\n{name}: {errors}"));
            }
            // A file that the model never read stays unknown to it.
            if context.was_seen(&change.path, &before) == Some(true) {
                context.mark_written(&change.path, after, false);
            }
        }
        ToolOutput::ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{edit::EditFile, read::ReadFile, testing::Project};

    fn project() -> Project {
        Project::new(&[
            (
                "src/user.js",
                "export function getUser(id) {\n  return id;\n}\n",
            ),
            (
                "src/log.js",
                "import * as users from './user.js';\n\
                 export const getUserAgent = () => users.getUser(1);\n",
            ),
            ("README.md", "Call `getUser(id)`.\r\n"),
            ("other/a.txt", "getUser\n"),
        ])
    }

    #[tokio::test]
    async fn a_name_is_renamed_in_the_whole_project() {
        let project = project();
        project
            .call(&ReadFile, json!({"path": "src/user.js"}))
            .await;
        let input = json!({"old_name": "getUser", "new_name": "findUser"});
        let output = project.call(&Rename, input.clone()).await;
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(project.text("README.md"), "Call `findUser(id)`.\r\n");
        let log = project.text("src/log.js");
        assert!(
            log.contains("getUserAgent = () => users.findUser(1)"),
            "{log}"
        );
        for part in [
            "README.md:1: Call `findUser(id)`.",
            "log.js:2:",
            "stay as they are: getUserAgent.",
        ] {
            assert!(output.text.contains(part), "{}", output.text);
        }
        // The model knows this file, and can go on with it.
        let edit = json!({"path": "src/user.js", "old_text": "return id", "new_text": "return 1"});
        assert!(!project.call(&EditFile, edit).await.is_error);
        let again = project.call(&Rename, input).await;
        assert!(
            again.is_error && again.text.contains("getUserAgent"),
            "{}",
            again.text
        );
    }

    #[tokio::test]
    async fn it_can_be_kept_to_one_folder_and_says_if_the_name_is_taken() {
        let project = project();
        let input = json!({"old_name": "getUser", "new_name": "id", "path": "src"});
        let output = project.call(&Rename, input).await;
        assert!(
            output.text.contains("had the name id before"),
            "{}",
            output.text
        );
        assert_eq!(project.text("other/a.txt"), "getUser\n");
        for (old, new) in [("getUser()", "x"), ("id", ""), ("id", "id"), ("a b", "c")] {
            let input = json!({"old_name": old, "new_name": new});
            assert!(project.call(&Rename, input).await.is_error, "{old}");
        }
        let input = json!({"old_name": "id", "new_name": "x", "path": ".."});
        assert!(project.call(&Rename, input).await.is_error);
    }

    #[test]
    fn each_file_is_checked_and_shown() {
        let project = project();
        let input = json!({"old_name": "getUser", "new_name": "findUser"});
        let prepared = Rename.prepare(input, &project.context).unwrap();
        let Access::WriteAll(paths) = &prepared.access else {
            panic!("{:?}", prepared.access);
        };
        assert_eq!(paths.len(), 4);
        assert_eq!(prepared.title, "Rename getUser to findUser in 4 files");
        let diff = prepared.diff.unwrap();
        assert_eq!(diff.matches("\n+++ ").count(), 4);
        assert!(diff.starts_with("--- README.md\n+++ README.md\n"), "{diff}");
    }
}

//! Changes several files as one step.

use std::path::{Path, PathBuf};

use super::{diff, mistakes, save};
use crate::{Access, ToolContext, paths};

pub struct FileChange {
    pub path: PathBuf,
    /// `None` if there was no file.
    pub before: Option<String>,
    pub after: String,
}

pub fn access(changes: &[FileChange]) -> Access {
    Access::WriteAll(changes.iter().map(|change| change.path.clone()).collect())
}

pub fn diffs(root: &Path, changes: &[FileChange]) -> String {
    let diffs = changes.iter().map(|change| {
        let name = paths::display(root, &change.path);
        let before = change.before.as_deref().unwrap_or_default();
        diff(&name, change.before.is_none(), before, &change.after)
    });
    diffs.collect()
}

/// Writes all files, and returns what is wrong in them now, for the model.
pub fn write(context: &ToolContext, changes: Vec<FileChange>) -> Result<String, String> {
    let root = &context.root;
    // The user may have taken a while to approve it, and half a change would be worse than none.
    for FileChange { path, before, .. } in &changes {
        let is_same = match before {
            Some(before) => std::fs::read(path).is_ok_and(|now| now == before.as_bytes()),
            None => !path.exists(),
        };
        if !is_same {
            let name = paths::display(root, path);
            return Err(format!(
                "Nothing was changed: {name} changed meanwhile. Do it again."
            ));
        }
    }
    for (index, change) in changes.iter().enumerate() {
        save(&change.path, change.after.as_bytes()).map_err(|error| {
            format!(
                "Cannot write {}: {error}. {index} of {} files were changed before that.",
                paths::display(root, &change.path),
                changes.len()
            )
        })?;
    }
    let mut notes = String::new();
    for FileChange {
        path,
        before,
        after,
    } in changes
    {
        let (before, after) = (before.map(String::into_bytes), after.into_bytes());
        if let Some(errors) = mistakes::note(context, &path, before.as_deref(), &after) {
            notes.push_str(&format!("\n{}: {errors}", paths::display(root, &path)));
        }
        let is_known = match &before {
            Some(before) => context.was_seen(&path, before) == Some(true),
            None => true,
        };
        // A file that the model never read stays unknown to it.
        if is_known {
            context.mark_written(&path, after, before.is_none());
        }
    }
    Ok(notes)
}

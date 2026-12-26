//! Names mistakes in a file right after a change, and again after each further one until they are gone.

use std::path::Path;

use crate::{ToolContext, imports, paths, syntax};

const STILL: &str = "[This was wrong before too, and this change did not correct it.]\n";

/// What the model has to correct in a file that it just wrote. A mistake that was there before it touched the
/// file is left alone, because the code may be right and the check wrong.
pub fn note(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    let mut broken = context.broken.lock().unwrap();
    let was_broken = broken.contains(path);
    let before = before.filter(|_| !was_broken);
    let errors = errors(context, path, before, after);
    match &errors {
        Some(_) => broken.insert(path.into()),
        None => broken.remove(path),
    };
    let again = if was_broken { STILL } else { "" };
    errors.map(|errors| format!("{errors}{again}"))
}

fn errors(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    syntax::new_errors(path, before, after)
        .or_else(|| imports::new_errors(&context.root, path, before, after))
}

/// The mistake that the model has left in a file, for a change that could not be made.
pub fn open(context: &ToolContext, path: &Path, content: &[u8]) -> Option<String> {
    let is_broken = context.broken.lock().unwrap().contains(path);
    is_broken.then(|| errors(context, path, None, content))?
}

/// All files that the model has left with a mistake, and what is wrong in them now. One that was corrected in
/// another way, such as by a command or in the file that it imports, is not among them.
pub fn all_open(context: &ToolContext) -> Option<String> {
    let mut paths: Vec<_> = context.broken.lock().unwrap().iter().cloned().collect();
    paths.sort();
    let open = paths.iter().filter_map(|path| {
        let content = std::fs::read(path).ok()?;
        let errors = errors(context, path, None, &content)?;
        Some(format!(
            "{}:\n{errors}",
            paths::display(&context.root, path)
        ))
    });
    let open: Vec<String> = open.collect();
    (!open.is_empty()).then(|| open.join("\n"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{
        edit::{EditFile, WriteFile},
        read::ReadFile,
        testing::Project,
    };

    #[tokio::test]
    async fn a_mistake_is_named_until_it_is_gone() {
        let project = Project::new(&[("old.js", "let = ;;)\n")]);
        let write = async |path: &str, content: &str| {
            let input = json!({"path": path, "content": content});
            project.call(&WriteFile, input).await.text
        };
        assert!(write("a.js", "f(1;\n").await.contains("syntax error"));
        let again = write("a.js", "f(2;\n").await;
        assert!(
            again.contains("syntax error") && again.contains("wrong before too"),
            "{again}"
        );
        assert!(!write("a.js", "f(2);\n").await.contains("syntax error"));
        let new = write("a.js", "f(3;\n").await;
        assert!(
            new.contains("syntax error") && !new.contains("wrong before too"),
            "{new}"
        );

        // The same again changes nothing, and an edit that fails does not hide it.
        let same = write("a.js", "f(3;\n").await;
        assert!(
            same.contains("nothing changed") && same.contains("syntax error"),
            "{same}"
        );
        let input = json!({"path": "a.js", "old_text": "f(2);", "new_text": "f(3;"});
        let failed = project.call(&EditFile, input).await;
        assert!(
            failed.is_error && failed.text.contains("syntax error"),
            "{}",
            failed.text
        );

        // At the end only what is still wrong counts, however it was corrected.
        let open = project.context.mistakes().unwrap();
        assert!(
            open.starts_with("a.js:\n") && open.contains("syntax error"),
            "{open}"
        );
        std::fs::write(project.context.root.join("a.js"), "f(3);\n").unwrap();
        assert_eq!(project.context.mistakes(), None);

        // Somebody else wrote this one.
        project.call(&ReadFile, json!({"path": "old.js"})).await;
        assert!(!write("old.js", "let = ;)\n").await.contains("syntax error"));
    }
}

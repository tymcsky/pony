//! Finds imports that lead nowhere, right after a change. A small model often takes a new function from the
//! wrong file, or a name that nobody defines. That is no syntax error, and without a run nobody notices.

mod exports;
mod python;
mod script;

use std::path::Path;

const MAX_SHOWN: usize = 5;
/// How many files next to the right one are read to find out where a name is.
const MAX_NEIGHBOURS: usize = 60;
const MAX_LISTED: usize = 12;

/// Describes the imports in a file that lead nowhere since a change. Only files below `root` are looked at.
pub fn new_errors(root: &Path, path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<String> {
    let find = match () {
        () if script::is_script(path) => script::errors,
        () if python::is_python(path) => python::errors,
        () => return None,
    };
    let mut errors = find(root, path, after);
    if errors.is_empty() {
        return None;
    }
    let old = before.map_or(Vec::new(), |before| find(root, path, before));
    errors.retain(|error| !old.contains(error));
    errors.truncate(MAX_SHOWN);
    if errors.is_empty() {
        return None;
    }
    Some(format!(
        "[An import in this file leads nowhere, so the program would stop there. Fix it next, unless you \
         are about to write what is missing:]\n{}\n",
        errors.join("\n")
    ))
}

/// The name of another file in the same folder that passes the test.
fn neighbour(path: &Path, has_name: impl Fn(&Path) -> bool) -> Option<String> {
    let entries = path.parent()?.read_dir().ok()?;
    let mut paths: Vec<_> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && (script::is_script(path) || python::is_python(path)))
        .take(MAX_NEIGHBOURS)
        .collect();
    paths.sort();
    let path = paths.into_iter().find(|path| has_name(path))?;
    Some(path.file_name()?.to_string_lossy().into_owned())
}

/// A list for the model that does not get too long. `None` if there is nothing in it.
fn listed<'a>(names: impl ExactSizeIterator<Item = &'a String>) -> Option<String> {
    let more = match names.len() > MAX_LISTED {
        true => " and others",
        false => "",
    };
    let names: Vec<&str> = names.take(MAX_LISTED).map(String::as_str).collect();
    (!names.is_empty()).then(|| names.join(", ") + more)
}

#[cfg(test)]
mod testing {
    use super::*;

    /// What is wrong with a new file in a project with these files.
    pub fn check(files: &[(&str, &str)], name: &str, text: &str) -> Option<String> {
        check_change(files, name, None, text)
    }

    pub fn check_change(
        files: &[(&str, &str)],
        name: &str,
        before: Option<&str>,
        after: &str,
    ) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let path = dir.path().join(name);
        new_errors(
            dir.path(),
            &path,
            before.map(str::as_bytes),
            after.as_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::testing::check_change;
    use crate::{edit::WriteFile, read::ReadFile, testing::Project};

    const MEAN: (&str, &str) = ("src/mean.js", "export function mean() {}\n");

    #[test]
    fn only_new_errors_count() {
        let old = "import { a } from './gone.js';\n";
        let change = |after: &str| check_change(&[MEAN], "index.js", Some(old), after);
        assert_eq!(change(&format!("{old}go();\n")), None);
        let error = change(&format!("{old}import {{ b }} from './src/mean.js';\n")).unwrap();
        assert!(error.contains("does not export b"), "{error}");
        assert!(!error.contains("gone.js"), "{error}");
    }

    #[tokio::test]
    async fn the_result_of_an_edit_names_it() {
        let project = Project::new(&[MEAN, ("index.js", "export {};\n")]);
        let write = async |text: &str| {
            let input = json!({"path": "index.js", "content": text});
            project.call(&ReadFile, json!({"path": "index.js"})).await;
            project.call(&WriteFile, input).await.text
        };
        let wrong = write("export { median } from './src/mean.js';\n").await;
        assert!(wrong.contains("does not export median"), "{wrong}");
        let right = write("export { mean } from './src/mean.js';\n").await;
        assert!(!right.contains("leads nowhere"), "{right}");
    }
}

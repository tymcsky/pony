//! Finds imports that lead nowhere, right after a change. A small model often takes a new function from the
//! wrong file, or a name that nobody defines. That is no syntax error, and without a run nobody notices.

pub mod bindings;
pub mod body;
mod built_in;
mod correct;
pub mod endings;
mod exports;
pub mod loose;
pub mod mentioned;
pub mod moved_out;
pub mod nested;
pub mod node;
mod of_itself;
pub mod pieces;
pub mod public;
mod python;
mod scopes;
mod script;
mod undeclared;
mod unimported;
mod wrong_path;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

pub use correct::{Correction, correct};
pub use of_itself::correct as without_itself;
pub use python::is_python;
pub use script::is_script;
pub use unimported::correct as add_missing;
pub use wrong_path::correct as correct_paths;

use crate::{paths, search};

const MAX_SHOWN: usize = 5;
/// How many files are read to find out where a name is.
const MAX_FILES: usize = 500;
const MAX_LISTED: usize = 12;

/// Where a file can get a name from.
struct Place {
    /// The path in the project.
    file: String,
    /// How an import names the file, if that is certain.
    source: Option<String>,
}

/// Describes the imports in a file that lead nowhere since a change. Only files below `root` are looked at.
pub fn new_errors(root: &Path, path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<String> {
    let find = match () {
        () if script::is_script(path) => script::errors,
        () if python::is_python(path) => python::errors,
        () => return None,
    };
    let errors = only_new(find, root, path, before, after)?;
    Some(format!(
        "[The change was made, but an import that you wrote leads nowhere, so the program would stop there. \
         Write another one next, unless you are about to write what is missing:]\n{errors}\n"
    ))
}

/// Describes the names that a file uses since a change without an import, although another file has them.
pub fn new_unimported(
    root: &Path,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    if !script::is_script(path) && !python::is_python(path) {
        return None;
    }
    unimported_in(unimported::errors, root, path, before, after)
}

/// The same for names that the other file has only for itself.
pub fn new_hidden(root: &Path, path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<String> {
    if !script::is_script(path) {
        return None;
    }
    unimported_in(unimported::hidden_errors, root, path, before, after)
}

fn unimported_in(
    find: fn(&Path, &Path, &[u8]) -> Vec<String>,
    root: &Path,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    let errors = only_new(find, root, path, before, after)?;
    Some(format!(
        "[The change was made, but an import is missing, so the program would stop there. Add it next:]\n\
         {errors}\n"
    ))
}

/// Describes what the tests in a file use since a change, although nothing here defines it.
pub fn new_undefined(
    root: &Path,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    let errors = only_new(node::errors, root, path, before, after)?;
    Some(format!(
        "[The change was made, but the tests cannot run like this. Correct it next:]\n{errors}\n"
    ))
}

/// Describes names that get a value since a change, although nothing declares them.
pub fn new_undeclared(
    root: &Path,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    let errors = only_new(undeclared::errors, root, path, before, after)?;
    Some(format!(
        "[The change was made, but the program would stop where it gets to this. Correct it next:]\n{errors}\n"
    ))
}

fn only_new(
    find: fn(&Path, &Path, &[u8]) -> Vec<String>,
    root: &Path,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    let mut errors = find(root, path, after);
    if errors.is_empty() {
        return None;
    }
    let old = before.map_or(Vec::new(), |before| find(root, path, before));
    errors.retain(|error| !old.contains(error));
    errors.truncate(MAX_SHOWN);
    (!errors.is_empty()).then(|| errors.join("\n"))
}

/// The names of the parts of `path` that are copies of parts of another file, and that file.
pub fn copies(root: &Path, path: &Path, code: &str) -> Option<(PathBuf, Vec<String>)> {
    if !script::is_script(path) && !python::is_python(path) {
        return None;
    }
    let own = pieces::of(path, code)?;
    let name = own.iter().find_map(|piece| piece.names.first())?;
    let mut others = files_with(root, path, name).filter(|other| other != path);
    others.find_map(|other| {
        let text = std::fs::read_to_string(&other).ok()?.replace("\r\n", "\n");
        let theirs = pieces::of(&other, &text).filter(|_| can_move(&other, path))?;
        let is_copy =
            |piece: &&pieces::Piece| theirs.iter().any(|old| old.is_same(&text, piece, code));
        let names = own
            .iter()
            .filter(is_copy)
            .flat_map(|piece| piece.names.clone());
        let names: Vec<String> = names.collect();
        (!names.is_empty()).then_some((other, names))
    })
}

/// Whether code can move from one file to the other, with imports that Pony knows.
pub fn can_move(from: &Path, to: &Path) -> bool {
    let both = |is: fn(&Path) -> bool| is(from) && is(to);
    both(python::is_python) || (both(script::is_script) && script::is_module(from))
}

/// The names that a file uses, but neither defines nor imports. Empty if it cannot be told.
pub fn unknown(path: &Path, content: &[u8]) -> BTreeSet<String> {
    let is_known = script::is_script(path) || python::is_python(path);
    let unknown = is_known.then(|| unimported::unknown(path, content));
    unknown.flatten().unwrap_or_default()
}

/// The code of the only part of a file that defines this name at its top level.
pub fn code_of(path: &Path, content: &[u8], name: &str) -> Option<String> {
    let code = std::str::from_utf8(content).ok()?;
    let pieces = pieces::of(path, code)?;
    let mut found = pieces
        .iter()
        .filter(|piece| piece.names.iter().any(|its| its == name));
    let piece = found.next().filter(|_| found.next().is_none())?;
    Some(piece.code(code).to_owned())
}

/// The names that a file defines at its top level, each with the line that starts it.
pub fn defined_in(path: &Path, content: &[u8]) -> Vec<(String, String)> {
    let is_known = script::is_script(path) || python::is_python(path);
    let code = std::str::from_utf8(content).ok().filter(|_| is_known);
    let pieces = code.and_then(|code| Some((code, pieces::of(path, code)?)));
    let Some((code, pieces)) = pieces else {
        return Vec::new();
    };
    let names = pieces.into_iter().flat_map(|piece| {
        let line = piece.first_line(code).to_owned();
        piece
            .names
            .into_iter()
            .map(move |name| (name, line.clone()))
    });
    names.collect()
}

/// The names that a file of JavaScript or TypeScript makes and exports. Empty for others.
pub fn made(path: &Path, content: &[u8]) -> Vec<String> {
    let exports = script::is_script(path).then(|| exports::Exports::in_text(path, content));
    let names = exports.flatten().map(exports::Exports::into_own);
    names.unwrap_or_default()
}

/// What to tell the model if the output of a command says that a name cannot be imported. Small models then
/// doubt the way in which the language does imports, and do not look at the file.
pub fn hint(root: &Path, output: &str) -> Option<String> {
    const SCRIPT: &str = "does not provide an export named '";
    const PYTHON: &str = "cannot import name '";
    let named = |sign: &str| Some(output.split_once(sign)?.1.split_once('\'')?.0);
    // It is not known which file the error means, so the search begins at the top of the project.
    let top = root.join("index");
    let (name, file) = match (named(SCRIPT), named(PYTHON)) {
        (Some(name), _) => (name, script::file_with(root, &top, name)?),
        (None, Some(name)) => (name, python::file_with(root, &top, name)?),
        (None, None) => return None,
    };
    Some(format!(
        "[{name} is in {file}. The file that the error names does not have it. Take it from {file}, \
         or pass it on in the other one.]"
    ))
}

/// Another file of the project that passes the test, with its path in the project. One in the folder of
/// `path` is the most likely.
fn other_file(
    root: &Path,
    path: &Path,
    name: &str,
    has_name: impl Fn(&Path) -> bool,
) -> Option<String> {
    let mut others = files_with(root, path, name).filter(|other| other != path);
    let found = others.find(|other| has_name(other))?;
    Some(paths::display(root, &found).replace('\\', "/"))
}

/// The file that defines a function, if there is no second one with this name.
pub fn only_file_with(root: &Path, name: &str) -> Option<PathBuf> {
    correct::only_file(
        root,
        root,
        &root.join("a"),
        name,
        |path| match exports::Exports::of(path) {
            Some(exports) => exports.makes(name),
            None => std::fs::read(path).is_ok_and(|text| {
                let names = crate::syntax::definitions(path, &text);
                names.iter().any(|other| other == name)
            }),
        },
    )
}

/// The files of the project that have a word. Those in the folder of `path` come first, and again at the end.
fn files_with(root: &Path, path: &Path, word: &str) -> impl Iterator<Item = PathBuf> {
    let beside = path.parent().and_then(|folder| folder.read_dir().ok());
    let beside = beside.into_iter().flatten().flatten();
    let mut beside: Vec<_> = beside.map(|entry| entry.path()).collect();
    beside.sort();
    let is_code = |path: &PathBuf| script::is_script(path) || python::is_python(path);
    beside
        .into_iter()
        .chain(search::walk(root))
        .filter(is_code)
        .take(MAX_FILES)
        // Most files do not have the word at all, so they need not be read as code.
        .filter(|path| std::fs::read(path).is_ok_and(|text| has_bytes(&text, word.as_bytes())))
}

fn has_bytes(text: &[u8], part: &[u8]) -> bool {
    text.windows(part.len()).any(|window| window == part)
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

    pub fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        dir
    }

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
        let dir = project(files);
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

    #[test]
    fn an_error_of_a_program_is_explained() {
        let project = Project::new(&[
            MEAN,
            ("index.js", "export { mean as avg } from './src/mean.js';\n"),
            ("stats.py", "def median(): pass\n"),
        ]);
        let hint = |output: &str| super::hint(&project.context.root, output);
        let script = "SyntaxError: The requested module './index.js' does not provide an export named 'mean'\n";
        assert!(
            hint(script)
                .unwrap()
                .starts_with("[mean is in src/mean.js.")
        );
        let python = "ImportError: cannot import name 'median' from 'calc' (/p/calc.py)";
        assert!(hint(python).unwrap().starts_with("[median is in stats.py."));
        let unknown = "ImportError: cannot import name 'mode' from 'calc'";
        assert_eq!(hint(unknown), None);
        assert_eq!(hint("SyntaxError: Unexpected token"), None);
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

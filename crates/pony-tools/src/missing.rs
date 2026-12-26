//! Finds a file that a failed command names although there is none, so that the model corrects the
//! name instead of looking for another cause.

use std::{fs, path::Path};

use crate::{ToolContext, paths, search::walk};

/// What shells and programs say about a file that is not there.
const SIGNS: [&str; 5] = [
    "is not recognized",
    "cannot find path",
    "no such file",
    "not found",
    "does not exist",
];
/// Folders with more than this are not searched for a name that is close.
const MAX_NAMES: usize = 2_000;
/// How many files of the project are looked at for one with the same name, and how many of them are named.
const MAX_WALKED: usize = 20_000;
const MAX_SAME: usize = 3;

/// What to tell the model about the first such file in the project or among its tools. Elsewhere the
/// names of other files are not for the model.
pub(crate) fn hint(context: &ToolContext, output: &str) -> Option<String> {
    // Windows PowerShell breaks lines anywhere between two words.
    let words: Vec<_> = output.split_whitespace().collect();
    let lower = words.join(" ").to_lowercase();
    if !SIGNS.iter().any(|sign| lower.contains(sign)) {
        return None;
    }
    let folders = [Some(&context.root), context.tools.as_ref()];
    let is_open = |path: &Path| {
        // With `..` a path could lead out again.
        !path.components().any(|part| part.as_os_str() == "..")
            && folders.iter().flatten().any(|f| path.starts_with(f))
    };
    let missing = output
        .lines()
        .flat_map(|line| line.split(['\'', '"']).flat_map(|part| part.split(": ")))
        .map(|part| Path::new(part.trim()))
        .find(|path| {
            is_open(path)
                && path.try_exists().is_ok_and(|exists| !exists)
                // A link could lead out too.
                && path.parent().is_some_and(is_real_folder)
        })?;
    let name = missing.file_name()?.to_str()?;
    let close = closest(name, missing.parent()?);
    let close = close.map_or(String::new(), |close| {
        format!(" The closest name in that folder is {close}.")
    });
    Some(format!(
        "[There is no file {}.{close}]",
        paths::display(&context.root, missing)
    ))
}

/// Says where files with this name are, for a path that leads to none. Models often forget a folder.
pub(crate) fn same_name(context: &ToolContext, path: &Path) -> Option<String> {
    let name = path.file_name()?;
    let found = walk(&context.root).take(MAX_WALKED);
    let found = found.filter(|file| file.file_name() == Some(name));
    let found: Vec<_> = found
        .take(MAX_SAME)
        .map(|file| paths::display(&context.root, &file))
        .collect();
    (!found.is_empty()).then(|| format!("Did you mean {}?", found.join(" or ")))
}

fn is_real_folder(path: &Path) -> bool {
    path.is_dir() && paths::canonical(path).is_ok_and(|real| real == path)
}

/// The name in a folder that has the most in common with this one, if that is at least half of it.
fn closest(name: &str, folder: &Path) -> Option<String> {
    let names = fs::read_dir(folder).ok()?.take(MAX_NAMES).flatten();
    let names = names.filter_map(|entry| entry.file_name().into_string().ok());
    let (common, best) = names
        .map(|other| (in_common(name, &other), other))
        .max_by_key(|(common, other)| (*common, std::cmp::Reverse(other.len())))?;
    (common * 2 >= name.chars().count()).then_some(best)
}

/// How many letters two names share at their start and at their end.
fn in_common(one: &str, other: &str) -> usize {
    let (one, other): (Vec<_>, Vec<_>) = (
        one.to_lowercase().chars().collect(),
        other.to_lowercase().chars().collect(),
    );
    let same = |(a, b): &(&char, &char)| a == b;
    let start = one.iter().zip(&other).take_while(same).count();
    let (one, other) = (&one[start..], &other[start..]);
    let end = one.iter().rev().zip(other.iter().rev());
    start + end.take_while(same).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[test]
    fn a_wrong_name_leads_to_the_closest_one() {
        let project = Project::new(&[
            ("bin/engine_v4_win64.exe", ""),
            ("bin/engine_v4_win64_console.exe", ""),
            ("bin/readme.md", ""),
        ]);
        let folder = project.context.root.join("bin");
        let wrong = folder.join("engine_v4_console.exe");
        for output in [
            format!(
                "& : The term '{}' is not \r\nrecognized as the name of a cmdlet.\r\n    + \
                 CategoryInfo : ObjectNotFound: (C:\\Users\\Ada\\...console.exe:String)",
                wrong.display()
            ),
            format!(
                "bash: line 1: {}: No such file or directory",
                wrong.display()
            ),
        ] {
            let hint = hint(&project.context, &output).unwrap();
            assert!(hint.contains("There is no file"), "{hint}");
            assert!(hint.contains("is engine_v4_win64_console.exe."), "{hint}");
        }
        let other = folder.join("zzz").display().to_string();
        let hint = hint(&project.context, &format!("'{other}' does not exist")).unwrap();
        assert!(!hint.contains("closest"), "{hint}");
    }

    #[test]
    fn a_forgotten_folder_is_named() {
        let project = Project::new(&[("src/page.js", ""), ("test/page.js", ""), ("a.js", "")]);
        let same = |name: &str| same_name(&project.context, &project.context.root.join(name));
        let found = same("page.js").unwrap();
        assert_eq!(found, "Did you mean src/page.js or test/page.js?");
        assert_eq!(same("b.js"), None);
    }

    #[test]
    fn files_that_exist_or_are_elsewhere_are_not_named() {
        let project = Project::new(&[("a.txt", "")]);
        let elsewhere = tempfile::tempdir().unwrap();
        for path in [
            project.context.root.join("a.txt"),
            elsewhere.path().join("a.txt"),
            project.context.root.join("..").join("b.txt"),
        ] {
            let output = format!("'{}' does not exist", path.display());
            assert_eq!(hint(&project.context, &output), None, "{output}");
        }
        let missing = project.context.root.join("b.txt");
        let output = format!("wrote '{}'", missing.display());
        assert_eq!(hint(&project.context, &output), None);
    }
}

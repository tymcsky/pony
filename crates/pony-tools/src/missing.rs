//! Finds a file that a failed command names although there is none, so that the model corrects the
//! name instead of looking for another cause.

use std::{fs, path::Path};

use crate::{ToolContext, paths};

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

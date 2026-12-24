//! Finds commands that name files which only the person may decide about: those that usually hold
//! secrets, and those of Git and of Pony itself.

use std::path::Path;

use pony_tools::{ShellKind, paths};

use crate::command;

/// Whether a command names a file that holds secrets, or one of Git's or Pony's own. The folder
/// `tools` is in Pony's own folder too, but the agent is told to use what is in there, so its path
/// does not count.
pub(super) fn names_guarded_files(script: &str, root: &Path, tools: Option<&Path>) -> bool {
    let script = plain(script);
    let is_secret = |word: &str| {
        paths::is_sensitive(Path::new(word))
            && paths::resolve(root, word).is_ok_and(|path| path.exists())
    };
    if script.split(ends_word).any(is_secret) {
        return true;
    }
    let is_own = |part: &str| matches!(part, ".git" | ".pony" | ".git*" | ".pony*");
    match tools {
        // With `..` the command could get from there to the rest of Pony's folder.
        Some(tools) if !parts(&script).any(|part| part == "..") => {
            parts(&without_folder(&script, &plain(&tools.to_string_lossy()))).any(is_own)
        }
        _ => parts(&script).any(is_own),
    }
}

/// Whether a command deletes something in the project's `.pony`.
pub(super) fn deletes_from_pony(script: &str, root: &Path, shell: ShellKind) -> bool {
    let own = root.join(".pony");
    command::deleted_files(script, shell).is_some_and(|files| {
        let mut files = files.iter();
        files.any(|file| paths::resolve(root, file).is_ok_and(|path| path.starts_with(&own)))
    })
}

/// Whether a path goes through a folder of Git or Pony.
pub(super) fn is_in_own_folder(path: &Path) -> bool {
    path.components().any(|part| {
        let part = part.as_os_str().to_string_lossy().to_lowercase();
        part == ".git" || part == ".pony"
    })
}

/// The same spelling for all ways to write a path.
fn plain(text: &str) -> String {
    text.to_lowercase().replace('\\', "/")
}

fn ends_word(c: char) -> bool {
    c.is_whitespace() || "'\"`,;:=|&<>(){}".contains(c)
}

/// The names in all paths of a script.
fn parts(script: &str) -> impl Iterator<Item = &str> {
    script.split(ends_word).flat_map(|word| word.split('/'))
}

/// Leaves out a folder where a script names it or something in it, but not where a longer path or
/// name only contains the same text.
fn without_folder(script: &str, folder: &str) -> String {
    let mut kept = String::new();
    let mut rest = script;
    while let Some(at) = rest.find(folder).filter(|_| !folder.is_empty()) {
        let (before, found) = rest.split_at(at);
        let (name, after) = found.split_at(folder.len());
        kept.push_str(before);
        let starts = kept.chars().next_back().is_none_or(ends_word);
        let ends = after
            .chars()
            .next()
            .is_none_or(|c| c == '/' || ends_word(c));
        if !(starts && ends) {
            kept.push_str(name);
        }
        rest = after;
    }
    kept + rest
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOOLS: &str = r"C:\Users\Some One\.pony\projects\game-1\tools";

    fn is_guarded(script: &str) -> bool {
        names_guarded_files(script, Path::new("/work"), Some(Path::new(TOOLS)))
    }

    #[test]
    fn the_tools_of_the_project_are_not_guarded() {
        for script in [
            r#"& "C:\Users\Some One\.pony\projects\game-1\tools\Godot.exe" --headless *> out.txt"#,
            r#"$dir = "C:\Users\Some One\.pony\projects\game-1\tools"; ls $dir"#,
            r"ls 'c:/users/some one/.pony/projects/game-1/tools/'; $a[0..5]",
        ] {
            assert!(!is_guarded(script), "{script}");
            let without = names_guarded_files(script, Path::new("/work"), None);
            assert!(without, "{script}");
        }
    }

    #[test]
    fn everything_else_of_pony_and_git_stays_guarded() {
        for script in [
            r#"cat "C:\Users\Some One\.pony\config.toml""#,
            r#"ls "C:\Users\Some One\.pony\projects\game-1""#,
            r#"ls "C:\Users\Some One\.pony\projects\game-1\tools-2""#,
            r#"ls "C:\Users\Some One\.pony\projects\other-2\tools""#,
            r#"cat "C:\Users\Some One\.pony\projects\game-1\tools\..\..\..\config.toml""#,
            r#"cd "C:\Users\Some One\.pony\projects\game-1\tools"; cat ../../../config.toml"#,
            r#"rm "C:\Users\Some One\.pony\projects\game-1\tools\x\.git\config""#,
            r#"& "C:\Users\Some One\.pony\projects\game-1\tools\a.exe" ~\.pony\config.toml"#,
            r#"ls "D:\copy\C:\Users\Some One\.pony\projects\game-1\tools\.pony""#,
            r"rm -r .git",
        ] {
            assert!(is_guarded(script), "{script}");
        }
    }

    #[test]
    fn a_secret_next_to_the_tools_stays_guarded() {
        let dir = tempfile::tempdir().unwrap();
        let script = r#"& "C:\Users\Some One\.pony\projects\game-1\tools\a.exe" server.key"#;
        let check = || names_guarded_files(script, dir.path(), Some(Path::new(TOOLS)));
        assert!(!check());
        std::fs::write(dir.path().join("server.key"), "").unwrap();
        assert!(check());
    }
}

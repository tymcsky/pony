//! Finds commands that name files which only the person may decide about: those that usually hold
//! secrets, and those of Git and of Pony itself.

use std::path::Path;

use pony_tools::{ShellKind, paths};

use crate::command;

/// Whether a command names a file that holds secrets, or one of Git's or Pony's own. The folders
/// `free` are in Pony's own folder too, but the agent is told to use what is in there, so their paths
/// do not count.
pub(super) fn names_guarded_files(script: &str, root: &Path, free: &[&Path]) -> bool {
    let script = without_logs(&plain(script), &plain(&root.to_string_lossy()));
    let is_secret = |word: &str| {
        paths::is_sensitive(Path::new(word))
            && paths::resolve(root, word).is_ok_and(|path| path.exists())
    };
    if script.split(ends_word).any(is_secret) {
        return true;
    }
    let is_own = |part: &str| matches!(part, ".git" | ".pony" | ".git*" | ".pony*");
    // With `..` the command could get from there to the rest of Pony's folder.
    if parts(&script).any(|part| part == "..") {
        return parts(&script).any(is_own);
    }
    let script = free.iter().fold(script, |script, folder| {
        without_folder(&script, &plain(&folder.to_string_lossy()))
    });
    parts(&script).any(is_own)
}

/// What to tell the agent if the only fault of a command is that it names `own`, where Pony keeps the
/// tools and artifacts of the project. A model can take that for the project itself, because both have
/// the project's name.
pub(super) fn mistaken_folder(
    script: &str,
    root: &Path,
    free: &[&Path],
    own: Option<&Path>,
) -> Option<String> {
    let own = own?;
    let with_own: Vec<&Path> = free.iter().copied().chain([own]).collect();
    if names_guarded_files(script, root, &with_own) {
        return None;
    }
    Some(format!(
        "This call did not run, because it names {own}, which is not the project folder. Pony only \
         keeps tools and saved files for the project there. The project with its code is in {root}. \
         If you meant the project, make the call again with that path. Files that are really in \
         Pony's folder can be read with read_file.",
        own = own.display(),
        root = root.display(),
    ))
}

/// Leaves out the files in the project's `.pony` that only hold what programs printed: all in `output`,
/// and texts and logs next to it. Pony reads nothing from them that could change what it does. Only
/// full paths count, because a command can go to another folder first.
fn without_logs(script: &str, root: &str) -> String {
    let folder = format!("{}/.pony/", root.trim_end_matches('/'));
    // With `..` the command could get from there to the rest of the folder.
    if parts(script).any(|part| part == "..") {
        return script.into();
    }
    let mut kept = String::new();
    let mut rest = script;
    while let Some(at) = rest.find(&folder) {
        let (before, found) = rest.split_at(at);
        let (own, after) = found.split_at(folder.len());
        kept.push_str(before);
        let end = after.find(ends_word).unwrap_or(after.len());
        let starts = kept.chars().next_back().is_none_or(ends_word);
        if starts && is_log(&after[..end]) {
            rest = &after[end..];
        } else {
            kept.push_str(own);
            rest = after;
        }
    }
    kept + rest
}

/// Whether this path in `.pony` can only be a log.
fn is_log(path: &str) -> bool {
    // Others could stand for something else, such as a variable.
    let is_plain = |c: char| c.is_alphanumeric() || "-_./*".contains(c);
    if !path.chars().all(is_plain) {
        return false;
    }
    match path.split_once('/') {
        Some((folder, _)) => folder == "output",
        None => path == "output" || path.ends_with(".txt") || path.ends_with(".log"),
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

pub(super) fn ends_word(c: char) -> bool {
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
        names_guarded_files(script, Path::new("/work"), &[Path::new(TOOLS)])
    }

    #[test]
    fn only_the_folder_that_pony_keeps_for_the_project_is_a_mistake() {
        let root = Path::new(r"C:\work\game");
        let tools = Path::new(TOOLS);
        // Paths of Windows have no parent on other systems.
        let own = Path::new(r"C:\Users\Some One\.pony\projects\game-1");
        let told = |script: &str| mistaken_folder(script, root, &[tools], Some(own));
        for script in [
            r#"& "C:\Users\Some One\.pony\projects\game-1\tools\a.exe" --path "C:\Users\Some One\.pony\projects\game-1""#,
            r#"& "C:\Users\Some One\.pony\projects\game-1\start_game.bat""#,
        ] {
            let told = told(script).unwrap();
            assert!(told.contains(r"is in C:\work\game."), "{told}");
        }
        for script in [
            r#"ls "C:\Users\Some One\.pony\projects\other-2""#,
            r#"cat "C:\Users\Some One\.pony\projects\game-1\..\..\config.toml""#,
            r#"ls "C:\Users\Some One\.pony\projects\game-1"; cat ~\.pony\config.toml"#,
            r#"ls "C:\Users\Some One\.pony\projects\game-1"; rm .git\config"#,
        ] {
            assert_eq!(told(script), None, "{script}");
        }
    }

    #[test]
    fn the_tools_of_the_project_are_not_guarded() {
        for script in [
            r#"& "C:\Users\Some One\.pony\projects\game-1\tools\Godot.exe" --headless *> out.txt"#,
            r#"$dir = "C:\Users\Some One\.pony\projects\game-1\tools"; ls $dir"#,
            r"ls 'c:/users/some one/.pony/projects/game-1/tools/'; $a[0..5]",
        ] {
            assert!(!is_guarded(script), "{script}");
            let without = names_guarded_files(script, Path::new("/work"), &[]);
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
    fn logs_in_the_projects_own_folder_are_not_guarded() {
        let check = |script: &str| names_guarded_files(script, Path::new(r"C:\work\game"), &[]);
        for script in [
            r#"& "engine.exe" --path C:\work\game *> "C:\work\game\.pony\play_check.txt""#,
            r#"Remove-Item "C:\Work\game\.pony\a.txt","C:/work/game/.pony/b.log" -Force"#,
            r"Select-String -Path C:\work\game\.pony\output\4f164fd2\output.txt -Pattern x",
        ] {
            assert!(!check(script), "{script}");
        }
        for script in [
            r"rm C:\work\game\.pony\config.toml",
            r"rm C:\work\game\.pony",
            r"rm C:\work\game\.pony\*",
            r"rm C:\work\game\.pony\skills\x.txt",
            r"rm C:\work\game\.pony\a.txt C:\work\game\.pony\config.toml",
            r"rm C:\work\game\.pony\output\..\config.toml",
            r"rm C:\work\game\.pony\$name.txt",
            r"rm C:\work\game\.pony\my notes.txt",
            r"cat D:\copy\C:\work\game\.pony\a.txt",
            r"cat C:\Users\Ada\.pony\a.txt",
            r"cd ~; cat .pony\a.txt",
        ] {
            assert!(check(script), "{script}");
        }
    }

    #[test]
    fn a_secret_next_to_the_tools_stays_guarded() {
        let dir = tempfile::tempdir().unwrap();
        let script = r#"& "C:\Users\Some One\.pony\projects\game-1\tools\a.exe" server.key"#;
        let check = || names_guarded_files(script, dir.path(), &[Path::new(TOOLS)]);
        assert!(!check());
        std::fs::write(dir.path().join("server.key"), "").unwrap();
        assert!(check());
    }
}

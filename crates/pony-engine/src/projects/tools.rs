//! The programs and other things that the sessions of a project downloaded. They stay in a folder of
//! the project, and every session and agent is told where they are, so that nobody downloads them
//! again or searches the computer for them.

use std::{
    collections::VecDeque,
    fmt::Write as _,
    fs,
    path::{Path, PathBuf},
};

use pony_tools::{ShellKind, tools_variable};

/// How many entries of the folder the model is told about. It can list the others.
const MAX_LISTED: usize = 20;
/// How many programs are named of one download. The first ones are those that lie at the top.
const MAX_PROGRAMS: usize = 3;
const MAX_NAME: usize = 120;
/// A download can have very many files, so the search ends somewhere.
const MAX_VISITED: usize = 2_000;
const MAX_DEPTH: usize = 5;

/// The names at the top of the folder.
pub(super) fn names(folder: &Path) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
    // A file name can hold anything on Linux, and must not look like more lines of a list.
    let is_plain = |name: &String| !name.chars().any(char::is_control) && name.len() <= MAX_NAME;
    let mut names: Vec<_> = names.filter(is_plain).collect();
    names.sort();
    names
}

/// What the model is told about the folder at the start.
pub(crate) fn describe(folder: &Path, shell: ShellKind) -> String {
    let mut told = format!(
        "\n<tools>\nPrograms and other things that you download for this project belong in {}, which \
         commands find as {}, also in the sandbox. They stay there for all sessions and agents.",
        folder.display(),
        tools_variable(shell),
    );
    let names = names(folder);
    if names.is_empty() {
        told.push_str(
            " Nothing is there yet. If a program is not installed either, download it to there \
             instead of searching the disk for it.\n</tools>\n",
        );
        return told;
    }
    told.push_str(
        " These are there already. Use them, and do not download them again or search for them:\n",
    );
    for name in names.iter().take(MAX_LISTED) {
        writeln!(told, "- {}", line(folder, name)).unwrap();
    }
    if names.len() > MAX_LISTED {
        writeln!(told, "- and {} more", names.len() - MAX_LISTED).unwrap();
    }
    told.push_str("</tools>\n");
    told
}

/// Says where one of the entries is, and which programs are in it.
pub(super) fn line(folder: &Path, name: &str) -> String {
    let path = folder.join(name);
    if !path.is_dir() {
        return path.display().to_string();
    }
    let programs = programs(&path);
    if programs.is_empty() {
        return format!("{} (a folder)", path.display());
    }
    let programs = programs.iter().map(|path| path.display().to_string());
    programs.collect::<Vec<_>>().join(", ")
}

/// The first programs in a folder, from the top down.
fn programs(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = VecDeque::from([(folder.to_owned(), 1)]);
    let mut visited = 0;
    while let Some((folder, depth)) = folders.pop_front() {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut entries: Vec<_> = entries.take(MAX_VISITED - visited).collect();
        visited += entries.len();
        entries.sort_by_key(fs::DirEntry::file_name);
        for entry in entries {
            let path = entry.path();
            // This does not follow links, which could go round in circles.
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                if depth < MAX_DEPTH {
                    folders.push_back((path, depth + 1));
                }
            } else if is_program(&path) {
                found.push(path);
                if found.len() == MAX_PROGRAMS {
                    return found;
                }
            }
        }
    }
    found
}

#[cfg(windows)]
fn is_program(path: &Path) -> bool {
    let extension = path.extension().and_then(|extension| extension.to_str());
    extension.is_some_and(|extension| {
        ["exe", "cmd", "bat"].contains(&extension.to_ascii_lowercase().as_str())
    }) && is_plain(path)
}

#[cfg(not(windows))]
fn is_program(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let can_run = fs::metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let is_library = name.contains(".so") || name.ends_with(".dylib");
    can_run && !is_library && is_plain(path)
}

fn is_plain(path: &Path) -> bool {
    !path.to_string_lossy().chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Puts a program there, and returns its path.
    pub(crate) fn add_program(folder: &Path, name: &str) -> PathBuf {
        // Windows would keep a slash within a name that is joined as a whole.
        let mut path = folder.to_owned();
        path.extend(name.split('/'));
        path.as_mut_os_string().push(std::env::consts::EXE_SUFFIX);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, "").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        path
    }

    #[test]
    fn downloaded_programs_are_named_with_their_paths() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let empty = describe(folder, ShellKind::PowerShell);
        assert!(empty.contains("$env:PONY_TOOLS") && empty.contains("Nothing is there yet"));

        let deep = add_program(folder, "engine/a/b/helper");
        let engine = add_program(folder, "engine/engine");
        fs::write(folder.join("engine/readme.txt"), "").unwrap();
        fs::create_dir(folder.join("models")).unwrap();
        fs::write(folder.join("maps.zip"), "").unwrap();
        let told = describe(folder, ShellKind::Posix);
        let line = format!("- {}, {}\n", engine.display(), deep.display());
        assert!(told.contains(&line), "{told}");
        assert!(told.contains("maps.zip\n") && told.contains("models (a folder)\n"));
        assert!(!told.contains("readme") && !told.contains("Nothing"));
    }

    #[test]
    fn long_lists_are_cut() {
        let dir = tempfile::tempdir().unwrap();
        for number in 0..MAX_LISTED + 2 {
            fs::write(dir.path().join(format!("{number}.zip")), "").unwrap();
        }
        for number in 0..5 {
            add_program(dir.path(), &format!("many/{number}"));
        }
        let told = describe(dir.path(), ShellKind::Posix);
        assert!(told.contains("- and 3 more\n"));
        assert_eq!(programs(&dir.path().join("many")).len(), MAX_PROGRAMS);
    }
}

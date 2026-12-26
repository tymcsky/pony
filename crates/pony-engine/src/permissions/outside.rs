//! Finds commands that name files outside the project, for a sandbox that lets commands read everything.

use std::path::Path;

use pony_tools::paths;

use super::guarded::ends_word;

/// Folders with programs and what belongs to them, which are the same for every user.
const PROGRAMS: [&str; 9] = [
    "/usr", "/bin", "/sbin", "/lib", "/lib64", "/opt", "/nix", "/dev", "/System",
];

/// Whether a command names a file that is neither in the project nor a part of the system. This finds what
/// it names, not what it hides on purpose, or what a script does that it runs.
pub(super) fn names_other_files(script: &str, root: &Path) -> bool {
    let mut rest = script;
    while let Some((at, sign)) = rest.char_indices().find(|(_, c)| ends_word(*c)) {
        // `/(\d+)/` is a pattern in a script, and not the folder that has everything.
        let is_pattern = &rest[..at] == "/" && sign == '(';
        if !is_pattern && is_other(&rest[..at], root) {
            return true;
        }
        rest = &rest[at + sign.len_utf8()..];
    }
    is_other(rest, root)
}

fn is_other(word: &str, root: &Path) -> bool {
    // The shell puts the person's folder in here. What another variable holds is not known. Where `..`
    // leads depends on the folder that the command has gone to.
    let goes_up = word.split('/').any(|part| part == "..");
    if goes_up || word.starts_with('~') || word.contains("$HOME") {
        return true;
    }
    if !word.starts_with('/') {
        return false;
    }
    let Ok(path) = paths::resolve(root, word) else {
        return true;
    };
    // A pattern such as `/start/` in a script for sed looks like a path.
    let is_program = PROGRAMS.iter().any(|folder| path.starts_with(folder));
    path.exists() && !path.starts_with(root) && !is_program
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn only_files_of_the_project_and_the_system_are_known() {
        let folder = tempfile::tempdir().unwrap();
        let user = paths::canonical(folder.path()).unwrap();
        let root = user.join("work");
        fs::create_dir(&root).unwrap();
        fs::write(user.join("letter.txt"), "").unwrap();
        fs::write(root.join("a.log"), "").unwrap();
        let (root_name, user_name) = (root.display(), user.display());
        for script in [
            format!("sed -n '/start/,/end/p' {root_name}/a.log 2>/dev/null"),
            "/usr/bin/env python3 -c 'print(1/2)'".into(),
            "awk '{print $1}' a.log | sort | uniq -c".into(),
            "cd src && make".into(),
            r#"node -e "console.log([...'1h'.matchAll(/(\d)([smh])/g)])""#.into(),
        ] {
            assert!(!names_other_files(&script, &root), "{script}");
        }
        for script in [
            format!("cat {user_name}/letter.txt"),
            format!("cp --from={user_name}/letter.txt ."),
            "cat ../letter.txt".into(),
            "cd src && cat ../../letter.txt".into(),
            "cat ~/letter.txt".into(),
            "cat \"$HOME/letter.txt\" ${HOME}".into(),
            "ls /".into(),
            "grep -r x\u{3000}/ (b)".into(),
        ] {
            assert!(names_other_files(&script, &root), "{script}");
        }
    }
}

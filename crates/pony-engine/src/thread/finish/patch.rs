//! What changed in the files, for the check of a result.

use pony_tools::clip;

/// How each file begins in a patch from Git.
const START: &str = "diff --git ";
/// So much of a file's changes stays in any case, as long as there is room for its name.
const MIN_BYTES: usize = 200;

/// With more files than this, such as those of installed packages, nothing useful would be left of each.
const MAX_FILES: usize = 100;

/// A patch, file by file. It is empty if there are too many.
pub struct Patch<'a> {
    files: Vec<&'a str>,
}

impl<'a> Patch<'a> {
    pub fn new(patch: &'a str) -> Self {
        let mut files = Vec::new();
        let mut rest = patch;
        while !rest.is_empty() {
            // Lines of a file have a sign or a space in front, so this is never one of them.
            let end = rest.find(&format!("\n{START}")).map(|at| at + 1);
            let (file, after) = rest.split_at(end.unwrap_or(rest.len()));
            files.push(file);
            rest = after;
        }
        if files.len() > MAX_FILES {
            files.clear();
        }
        Patch { files }
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether the changes of a file are in here. The model can name it from the project folder or
    /// from the root of the disk.
    pub fn has(&self, path: &str) -> bool {
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./");
        !path.is_empty() && self.files.iter().any(|file| is_about(file, path))
    }

    /// The patch in at most about `max_bytes`. Every file keeps an equal share, and what short ones
    /// do not need goes to the longer ones, so that a lock file does not push out the code.
    pub fn fit(&self, max_bytes: usize) -> String {
        let mut sizes: Vec<_> = self.files.iter().map(|file| file.len()).collect();
        sizes.sort_unstable();
        let (mut room, mut share) = (max_bytes, max_bytes);
        for (index, size) in sizes.iter().enumerate() {
            share = room / (sizes.len() - index);
            if *size > share {
                break;
            }
            room -= size;
        }
        let share = share.max(MIN_BYTES);
        let files: Vec<_> = self.files.iter().map(|file| clip(file, share)).collect();
        clip(&files.join("\n"), max_bytes)
    }
}

fn is_about(file: &str, path: &str) -> bool {
    let first = file.lines().next().unwrap_or_default();
    // The name is there twice, as `a/name b/name`.
    let names = first.strip_prefix(START).unwrap_or_default();
    let name = names.get(names.len() / 2 + 1..).unwrap_or_default();
    let name = name.trim_matches('"').trim_start_matches("b/");
    let is_end_of = |long: &str, end: &str| {
        let rest = long.strip_suffix(end);
        rest.is_some_and(|rest| rest.is_empty() || rest.ends_with('/'))
    };
    !name.is_empty() && (is_end_of(path, name) || is_end_of(name, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, lines: usize) -> String {
        let lines = "+a line\n".repeat(lines);
        format!("{START}a/{name} b/{name}\n--- a/{name}\n+++ b/{name}\n@@ -0,0 +1 @@\n{lines}")
    }

    #[test]
    fn long_files_do_not_push_out_short_ones() {
        let patch = [
            file("Cargo.lock", 5_000),
            file("src/a.rs", 20),
            file("src/b.rs", 30),
        ];
        let patch = patch.concat();
        let text = Patch::new(&patch).fit(4_000);
        // The marks for what is left out come on top.
        assert!(text.len() <= 4_100, "{}", text.len());
        assert!(text.contains(&file("src/a.rs", 20)) && text.contains(&file("src/b.rs", 30)));
        assert!(text.contains("Cargo.lock"));
        // With enough room nothing is missing.
        assert!(Patch::new(&patch).fit(100_000).len() >= patch.len());
        assert!(Patch::new("").is_empty());
        assert!(Patch::new(&file("a", 1).repeat(MAX_FILES + 1)).is_empty());
    }

    #[test]
    fn files_are_found_however_they_are_named() {
        let patch = [file("app/src/a.rs", 1), file("app/my file.txt", 1)].concat();
        let patch = Patch::new(&patch);
        for path in [
            "src/a.rs",
            "./src/a.rs",
            r"C:\work\app\src\a.rs",
            "/work/app/src/a.rs",
            "my file.txt",
        ] {
            assert!(patch.has(path), "{path}");
        }
        for path in ["src/b.rs", "rc/a.rs", "", "."] {
            assert!(!patch.has(path), "{path}");
        }
    }
}

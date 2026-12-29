//! Finds the command that runs the tests which belong to a file.

use std::path::{Path, PathBuf};

use serde_json::Value;

/// How many files of a folder are looked at to find a test.
const MAX_FILES: usize = 100;

/// How to run the tests that belong to a file.
pub struct Found {
    /// Where, if that is not the folder of the project.
    folder: Option<PathBuf>,
    command: &'static str,
}

impl Found {
    /// For the model.
    pub fn in_words(&self) -> String {
        match &self.folder {
            None => format!("Run them now: {}", self.command),
            Some(folder) => format!("Run them now in {}: {}", folder.display(), self.command),
        }
    }

    /// For any shell.
    pub fn line(&self) -> String {
        match &self.folder {
            None => self.command.into(),
            Some(folder) => format!("cd '{}'; {}", folder.display(), self.command),
        }
    }
}

/// `None` if the project has no tests, or nothing tells how they run.
pub fn find(root: &Path, file: &str) -> Option<Found> {
    let of_folder: fn(&Path) -> Option<&'static str> = match file.rsplit_once('.')?.1 {
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" | "vue" | "svelte" => node,
        "py" => python,
        "rs" => |folder| folder.join("Cargo.toml").exists().then_some("cargo test"),
        "go" => |folder| folder.join("go.mod").exists().then_some("go test ./..."),
        _ => return None,
    };
    let file = root.join(file);
    let folders = file.ancestors().skip(1);
    let mut inside = folders.take_while(|folder| folder.starts_with(root));
    let (folder, command) =
        inside.find_map(|folder| of_folder(folder).map(|command| (folder, command)))?;
    Some(Found {
        folder: (folder != root).then(|| folder.to_owned()),
        command,
    })
}

fn node(folder: &Path) -> Option<&'static str> {
    // Without the file, or with one that cannot be read, this is not a package.
    let package = std::fs::read_to_string(folder.join("package.json")).ok()?;
    let package: Value = serde_json::from_str(&package).ok()?;
    match package["scripts"]["test"].as_str() {
        // `npm init` writes a script that only says that there are none.
        Some(script) if !script.contains("no test specified") => Some("npm test"),
        _ => has_test(folder, |name, text| {
            name.contains(".test.") && text.contains("node:test")
        })
        .then_some("node --test"),
    }
}

fn python(folder: &Path) -> Option<&'static str> {
    let is_test = |name: &str| name.starts_with("test_") && name.ends_with(".py");
    if !has_test(folder, |name, _| is_test(name)) {
        return None;
    }
    let is_plain = |name: &str, text: &str| is_test(name) && text.contains("import unittest");
    Some(match has_test(folder, is_plain) {
        true => "python -m unittest discover",
        false => "python -m pytest",
    })
}

/// Whether a file in one of the usual places passes the test, which gets its name and its text.
fn has_test(folder: &Path, is_test: impl Fn(&str, &str) -> bool) -> bool {
    ["", "test", "tests", "src"].iter().any(|place| {
        let Ok(entries) = folder.join(place).read_dir() else {
            return false;
        };
        entries.flatten().take(MAX_FILES).any(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let is_file = entry.file_type().is_ok_and(|kind| kind.is_file());
            // A file that is no text is no test either.
            is_file
                && name.contains("test")
                && std::fs::read_to_string(entry.path()).is_ok_and(|text| is_test(&name, &text))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_fits_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let found = |file: &str| find(dir.path(), file);
        let command = |file: &str| found(file).map_or(String::new(), |found| found.in_words());
        write("package.json", r#"{"type": "module"}"#);
        assert_eq!(command("src/a.js"), "");
        write("test/a.test.js", "import test from 'node:test';");
        assert_eq!(command("src/a.js"), "Run them now: node --test");
        write("ui/package.json", r#"{"scripts": {"test": "vitest"}}"#);
        assert!(command("ui/src/a.ts").ends_with("ui: npm test"));
        assert!(
            found("ui/src/a.ts")
                .unwrap()
                .line()
                .ends_with("ui'; npm test")
        );
        assert_eq!(found("src/a.js").unwrap().line(), "node --test");

        assert_eq!(command("a.rs"), "");
        write("Cargo.toml", "");
        assert_eq!(command("src/a.rs"), "Run them now: cargo test");

        assert_eq!(command("a.py"), "");
        write("tests/test_a.py", "def test_a(): pass");
        assert!(command("a.py").ends_with("python -m pytest"));
        write("tests/test_b.py", "import unittest");
        assert!(command("a.py").ends_with("python -m unittest discover"));
        assert_eq!(command("Makefile"), "");
    }
}

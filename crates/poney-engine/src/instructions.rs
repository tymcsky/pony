//! Instruction files: `AGENTS.md` and `CLAUDE.md`.

use std::{
    fs,
    path::{Path, PathBuf},
};

use poney_tools::paths;

const NAMES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const MAX_BYTES: usize = 100_000;

#[derive(Debug, Default)]
pub struct Instructions {
    pub files: Vec<(PathBuf, String)>,
    pub warnings: Vec<String>,
}

/// Collects the user's own instructions, then the project's from its top folder down to `root`.
pub fn load(home: &Path, root: &Path) -> Instructions {
    let mut found = Instructions::default();
    found.add_folder(home, home);
    let top = root
        .ancestors()
        .find(|folder| folder.join(".git").exists())
        .unwrap_or(root);
    let mut folders: Vec<_> = root
        .ancestors()
        .take_while(|folder| folder.starts_with(top))
        .collect();
    folders.reverse();
    for folder in folders {
        found.add_folder(folder, top);
    }
    found
}

impl Instructions {
    fn add_folder(&mut self, folder: &Path, within: &Path) {
        for path in NAMES.map(|name| folder.join(name)) {
            let Ok(real) = paths::canonical(&path) else {
                continue;
            };
            // A cloned project could link its instructions to a private file, which would then be
            // sent to the model.
            let within = paths::canonical(within).unwrap_or_else(|_| within.into());
            if !real.starts_with(within) {
                self.warn(&path, "it links to a file outside the project");
                continue;
            }
            match fs::read_to_string(&real) {
                Ok(text) if text.trim().is_empty() => {}
                Ok(text) if self.files.iter().any(|(_, known)| *known == text) => {}
                Ok(text) => {
                    let used: usize = self.files.iter().map(|(_, text)| text.len()).sum();
                    if used + text.len() > MAX_BYTES {
                        self.warn(&path, "the instructions are too long in total");
                    } else {
                        self.files.push((path, text));
                    }
                }
                Err(error) => self.warn(&path, &error.to_string()),
            }
        }
    }

    fn warn(&mut self, path: &Path, reason: &str) {
        self.warnings
            .push(format!("Ignored {}: {reason}.", path.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_read_from_the_outside_in() {
        let dir = tempfile::tempdir().unwrap();
        let base = paths::canonical(dir.path()).unwrap();
        let (home, top) = (base.join("home"), base.join("repo"));
        let root = top.join("app");
        for folder in [&home, &top.join(".git"), &root] {
            fs::create_dir_all(folder).unwrap();
        }
        fs::write(base.join("AGENTS.md"), "above the repository").unwrap();
        fs::write(home.join("AGENTS.md"), "user").unwrap();
        fs::write(top.join("AGENTS.md"), "repo").unwrap();
        fs::write(top.join("CLAUDE.md"), "repo").unwrap();
        fs::write(root.join("CLAUDE.md"), "app").unwrap();
        let found = load(&home, &root);
        let texts: Vec<_> = found.files.iter().map(|(_, text)| text.as_str()).collect();
        assert_eq!(texts, ["user", "repo", "app"]);
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_project_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        fs::create_dir_all(root.join(".git")).unwrap();
        fs::write(dir.path().join("secret"), "key").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret"), root.join("CLAUDE.md")).unwrap();
        let found = load(&dir.path().join("home"), &root);
        assert!(found.files.is_empty());
        assert_eq!(found.warnings.len(), 1);
    }
}

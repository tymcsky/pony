//! What a graphical client shows of a project next to the conversation: its changes, its files,
//! terminals, and the development servers it can start.
//!
//! Everything here is something the user does. The agent has its own tools, with permissions and a
//! sandbox, and never comes through this crate.

mod files;
mod git;
mod launch;
mod terminal;

use std::path::{Path, PathBuf};

use pony_tools::paths;

pub use files::{Entry, FileContent, MAX_TEXT};
pub use git::{Changes, FileChange, FileStatus, Scope};
pub use launch::Launch;
pub use terminal::{Attached, Command, Event, Size, Terminals};

/// One project folder.
#[derive(Clone, Debug)]
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn open(folder: &Path) -> Result<Self, String> {
        match paths::canonical(folder) {
            Ok(root) if root.is_dir() => Ok(Workspace { root }),
            _ => Err(format!("There is no folder {}.", folder.display())),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Finds the file that a path in the project means, and refuses the ones outside.
    pub fn resolve(&self, path: &str) -> Result<PathBuf, String> {
        let path = if path.is_empty() { "." } else { path };
        let full = paths::resolve(&self.root, path)?;
        match full.starts_with(&self.root) {
            true => Ok(full),
            false => Err(format!("{path} is outside the project.")),
        }
    }
}

#[cfg(test)]
mod testing {
    use super::*;

    pub struct Project {
        pub folder: tempfile::TempDir,
        pub workspace: Workspace,
    }

    impl Project {
        pub fn new(files: &[(&str, &str)]) -> Self {
            let folder = tempfile::tempdir().unwrap();
            let workspace = Workspace::open(folder.path()).unwrap();
            let project = Project { folder, workspace };
            for (path, text) in files {
                project.write(path, text);
            }
            project
        }

        pub fn write(&self, path: &str, text: &str) {
            let path = self.folder.path().join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
    }
}

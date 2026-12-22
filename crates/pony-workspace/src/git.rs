//! What has changed in a project, from Git.

use std::{env, fs, process::Command};

use serde::{Deserialize, Serialize};

use crate::Workspace;

/// The patch of a file is left out if it is longer.
const MAX_PATCH: usize = 400 * 1024;
/// New files beyond this many are only counted.
const MAX_UNTRACKED: usize = 500;
/// Git's name for a tree without files, to compare a repository without commits to.
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    /// Everything that is not committed yet.
    #[default]
    Uncommitted,
    /// Also the commits that the main branch does not have.
    Branch,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Changes {
    /// Whether the project is in a Git repository. Nothing else is known if not.
    pub repository: bool,
    /// `None` if no branch is checked out.
    pub branch: Option<String>,
    /// The branch that [`Scope::Branch`] compares with. `None` if there is none, or if it is the
    /// one that is checked out.
    pub base: Option<String>,
    pub files: Vec<FileChange>,
    /// How many more new files there are.
    pub omitted: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FileStatus {
    Added,
    Modified,
    Deleted,
    Renamed,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileChange {
    pub path: String,
    /// The path before a rename.
    pub old_path: Option<String>,
    pub status: FileStatus,
    pub added: usize,
    pub removed: usize,
    pub binary: bool,
    /// The hunks as a unified diff. `None` if they are too long, or if the file is not text.
    pub patch: Option<String>,
}

impl Workspace {
    pub fn changes(&self, scope: Scope) -> Result<Changes, String> {
        if self.git(&["rev-parse", "--is-inside-work-tree"]).is_err() {
            // Without Git itself, this would look like a folder without a repository.
            self.git(&["--version"])?;
            return Ok(Changes::default());
        }
        let line = |args: &[&str]| {
            let output = self.git(args).ok()?;
            let line = String::from_utf8_lossy(&output).trim().to_owned();
            (!line.is_empty()).then_some(line)
        };
        let branch = line(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
        let main = line(&[
            "symbolic-ref",
            "--quiet",
            "--short",
            "refs/remotes/origin/HEAD",
        ]);
        let candidates = ["origin/main", "origin/master", "main", "master"];
        let base = main
            .into_iter()
            .chain(candidates.map(String::from))
            .filter(|name| Some(name) != branch.as_ref())
            .find(|name| line(&["rev-parse", "--verify", "--quiet", name]).is_some());

        let head = line(&["rev-parse", "--verify", "--quiet", "HEAD"]);
        let from = match (&base, scope) {
            (Some(base), Scope::Branch) => line(&["merge-base", base, "HEAD"]).or(head),
            _ => head,
        };
        let from = from.unwrap_or_else(|| EMPTY_TREE.into());
        let mut files = self.tracked(&from)?;
        let untracked = self.git(&["ls-files", "--others", "--exclude-standard", "-z"])?;
        let untracked = String::from_utf8_lossy(&untracked);
        // A repository inside this one is listed as a folder.
        let untracked = untracked
            .split_terminator('\0')
            .filter(|path| !path.ends_with('/'));
        let omitted = untracked.clone().count().saturating_sub(MAX_UNTRACKED);
        files.extend(
            untracked
                .take(MAX_UNTRACKED)
                .map(|path| self.new_file(path)),
        );
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Changes {
            repository: true,
            branch,
            base,
            files,
            omitted,
        })
    }

    fn tracked(&self, from: &str) -> Result<Vec<FileChange>, String> {
        let diff = |format: &[&str]| {
            let mut args = vec![
                "diff",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "--find-renames",
                "--ignore-submodules=dirty",
                "--relative",
            ];
            args.extend(format);
            args.extend([from, "--"]);
            self.git(&args)
        };
        let counts = diff(&["--numstat", "-z"])?;
        let counts = String::from_utf8_lossy(&counts);
        let patches = diff(&["--patch", "--unified=3"])?;
        let patches = String::from_utf8_lossy(&patches);
        let patches = split_patches(&patches);

        let mut files = Vec::new();
        let mut fields = counts.split_terminator('\0');
        while let Some(field) = fields.next() {
            let mut parts = field.splitn(3, '\t');
            let mut count = || parts.next().unwrap_or_default().parse().ok();
            let (added, removed): (Option<usize>, Option<usize>) = (count(), count());
            let path = parts.next().unwrap_or_default();
            // The two paths of a rename follow in fields of their own.
            let (old_path, path) = match path {
                "" => (
                    fields.next().map(String::from),
                    fields.next().unwrap_or_default(),
                ),
                path => (None, path),
            };
            files.push(FileChange {
                path: path.into(),
                status: match old_path {
                    Some(_) => FileStatus::Renamed,
                    None => FileStatus::Modified,
                },
                old_path,
                added: added.unwrap_or(0),
                removed: removed.unwrap_or(0),
                binary: added.is_none(),
                patch: None,
            });
        }
        // Both lists have the same order. If a file changed in between they may not match, and the
        // next look at the project will be right.
        if files.len() == patches.len() {
            for (file, patch) in files.iter_mut().zip(patches) {
                let hunks = patch.find("\n@@").map(|at| at + 1);
                let head = &patch[..hunks.unwrap_or(patch.len())];
                if head.contains("\nnew file mode ") {
                    file.status = FileStatus::Added;
                } else if head.contains("\ndeleted file mode ") {
                    file.status = FileStatus::Deleted;
                }
                if !file.binary {
                    let hunks = hunks.map_or("", |at| &patch[at..]);
                    file.patch = (hunks.len() <= MAX_PATCH).then(|| hunks.into());
                }
            }
        }
        Ok(files)
    }

    /// A file that Git does not know yet, as if all of its lines were added.
    fn new_file(&self, path: &str) -> FileChange {
        let mut change = FileChange {
            path: path.into(),
            old_path: None,
            status: FileStatus::Added,
            added: 0,
            removed: 0,
            binary: false,
            patch: None,
        };
        let full = self.root.join(path);
        // A link can point to something outside the project.
        let small = fs::symlink_metadata(&full)
            .is_ok_and(|meta| meta.is_file() && meta.len() <= MAX_PATCH as u64);
        if !small {
            return change;
        }
        let text = fs::read(&full).map(String::from_utf8);
        let Ok(Ok(text)) = text else {
            change.binary = true;
            return change;
        };
        if text.contains('\0') {
            change.binary = true;
            return change;
        }
        change.added = text.lines().count();
        let mut patch = String::new();
        if change.added > 0 {
            patch = format!("@@ -0,0 +1,{} @@\n", change.added);
            for line in text.split_inclusive('\n') {
                patch.push('+');
                patch.push_str(line);
            }
            if !text.ends_with('\n') {
                patch.push_str("\n\\ No newline at end of file\n");
            }
        }
        change.patch = Some(patch);
        change
    }

    fn git(&self, args: &[&str]) -> Result<Vec<u8>, String> {
        let mut command = Command::new("git");
        // A variable from elsewhere could point to another repository.
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(&self.root)
            // Looking must not take the lock that a commit needs at the same time.
            .env("GIT_OPTIONAL_LOCKS", "0")
            .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
            .args(args);
        hide_window(&mut command);
        let output = command.output().map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => "Git is not installed.".to_owned(),
            _ => format!("Cannot start Git: {error}"),
        })?;
        match output.status.success() {
            true => Ok(output.stdout),
            false => {
                let error = String::from_utf8_lossy(&output.stderr);
                Err(format!("Git failed: {}", error.trim()))
            }
        }
    }
}

/// Windows opens a console window for each program that a graphical one starts, unless told not to.
fn hide_window(command: &mut Command) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let _ = command;
}

/// Lines of a file start with a space or a sign in a patch, so only headers start like this.
fn split_patches(text: &str) -> Vec<&str> {
    const HEAD: &str = "diff --git ";
    let mut starts: Vec<_> = text
        .match_indices(HEAD)
        .map(|(at, _)| at)
        .filter(|at| *at == 0 || text.as_bytes()[at - 1] == b'\n')
        .collect();
    starts.push(text.len());
    let mut patches: Vec<_> = starts.windows(2).map(|w| &text[w[0]..w[1]]).collect();
    patches.retain(|patch| !patch.is_empty());
    patches
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    fn repository(files: &[(&str, &str)]) -> Project {
        let project = Project::new(files);
        git(&project, &["init", "--quiet", "--initial-branch=main"]);
        commit(&project, "first");
        project
    }

    fn git(project: &Project, args: &[&str]) {
        project.workspace.git(args).unwrap();
    }

    fn commit(project: &Project, message: &str) {
        git(project, &["add", "--all"]);
        let author = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
        let rest = ["-c", "commit.gpgsign=false", "commit", "-qm", message];
        git(project, &[&author[..], &rest[..]].concat());
    }

    fn summary(changes: &Changes) -> Vec<(&str, FileStatus, usize, usize)> {
        let files = changes.files.iter();
        files
            .map(|f| (f.path.as_str(), f.status, f.added, f.removed))
            .collect()
    }

    #[test]
    fn a_folder_without_a_repository_has_no_changes() {
        let project = Project::new(&[("a.txt", "a")]);
        let changes = project.workspace.changes(Scope::Uncommitted).unwrap();
        assert_eq!(changes, Changes::default());
    }

    #[test]
    fn all_kinds_of_changes_are_found() {
        let long = "one\ntwo\nthree\nfour\nfive\n";
        let project = repository(&[
            ("edit.txt", "a\nb\n"),
            ("gone.txt", "x\n"),
            ("old name.txt", long),
        ]);
        project.write("edit.txt", "a\nB\nc\n");
        project.write("new ü.txt", "diff --git a b\nn");
        project.write("data.bin", "\0");
        let root = project.folder.path();
        fs::remove_file(root.join("gone.txt")).unwrap();
        fs::rename(root.join("old name.txt"), root.join("moved.txt")).unwrap();
        // Git only sees a rename once it knows the new file.
        git(&project, &["add", "moved.txt"]);

        let changes = project.workspace.changes(Scope::Uncommitted).unwrap();
        assert_eq!(changes.branch.as_deref(), Some("main"));
        assert_eq!(changes.base, None);
        assert_eq!(
            summary(&changes),
            [
                ("data.bin", FileStatus::Added, 0, 0),
                ("edit.txt", FileStatus::Modified, 2, 1),
                ("gone.txt", FileStatus::Deleted, 0, 1),
                ("moved.txt", FileStatus::Renamed, 0, 0),
                ("new ü.txt", FileStatus::Added, 2, 0),
            ]
        );
        assert!(changes.files[0].binary);
        assert_eq!(
            changes.files[1].patch.as_deref(),
            Some("@@ -1,2 +1,3 @@\n a\n-b\n+B\n+c\n")
        );
        assert_eq!(changes.files[3].old_path.as_deref(), Some("old name.txt"));
        assert_eq!(
            changes.files[4].patch.as_deref(),
            Some("@@ -0,0 +1,2 @@\n+diff --git a b\n+n\n\\ No newline at end of file\n")
        );
    }

    #[test]
    fn a_branch_is_compared_with_where_it_started() {
        let project = repository(&[("a.txt", "a\n")]);
        git(&project, &["checkout", "-qb", "feature"]);
        project.write("b.txt", "b\n");
        commit(&project, "second");
        project.write("c.txt", "c\n");
        let changes = |scope| project.workspace.changes(scope).unwrap();
        assert_eq!(changes(Scope::Uncommitted).files.len(), 1);
        let branch = changes(Scope::Branch);
        assert_eq!(branch.base.as_deref(), Some("main"));
        let paths: Vec<_> = branch.files.iter().map(|file| &file.path).collect();
        assert_eq!(paths, ["b.txt", "c.txt"]);
    }

    #[test]
    fn a_repository_without_commits_works() {
        let project = Project::new(&[("a.txt", "a\n")]);
        git(&project, &["init", "--quiet"]);
        git(&project, &["add", "a.txt"]);
        project.write("sub/b.txt", "b\n");
        let changes = project.workspace.changes(Scope::Branch).unwrap();
        assert_eq!(changes.files.len(), 2);
        // Only the part of the repository that is the project counts.
        let sub = Workspace::open(&project.folder.path().join("sub")).unwrap();
        let changes = sub.changes(Scope::Uncommitted).unwrap();
        assert_eq!(summary(&changes), [("b.txt", FileStatus::Added, 1, 0)]);
    }
}

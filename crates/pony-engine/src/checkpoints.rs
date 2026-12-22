//! Copies of the project's files, for undoing a turn.
//!
//! They are kept in a Git store of Pony's own, so the project's history and index are never
//! touched. Files that the project's `.gitignore` names are not saved.

use std::{
    borrow::BorrowMut,
    collections::HashMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use pony_tools::paths;
use tokio::{io::AsyncWriteExt, process::Command};

/// A project that takes longer than this is too large to be saved before each turn.
const TIME_LIMIT: Duration = Duration::from_secs(30);
/// Files are kept byte for byte, whatever the project's own attributes say.
const ATTRIBUTES: &str = "* -text -eol -filter -ident -working-tree-encoding\n";

#[derive(Debug)]
pub struct Checkpoints {
    root: PathBuf,
    /// The folder that Git works from: the top of the repository, so that all its ignore files
    /// count, or the project folder itself.
    top: PathBuf,
    store: PathBuf,
    index: PathBuf,
    /// The repository's own list of files to ignore.
    exclude: PathBuf,
}

/// Two sets of changes put together.
#[derive(Debug)]
pub struct Merged {
    pub tree: String,
    /// The files that differ from the first set.
    pub files: Vec<String>,
    /// The files that both sets changed in ways that do not fit.
    pub conflicts: Vec<String>,
}

/// A file in a copy, with the values that Git has for it.
#[derive(Clone, Debug, PartialEq)]
struct Entry {
    mode: String,
    object: String,
}

impl Entry {
    fn exists(&self) -> bool {
        self.mode != "000000"
    }

    /// Whether its content can be merged. The others are links and repositories.
    fn is_file(&self) -> bool {
        self.mode.starts_with("100")
    }
}

struct Difference {
    path: String,
    old: Entry,
    new: Entry,
}

/// What an undo did.
#[derive(Debug)]
pub struct Restored {
    /// The files that changed, as paths in the project.
    pub files: Vec<String>,
    /// The files as they were just before.
    pub before: String,
}

/// The folder with what all worktrees of a repository share. In a worktree, `.git` is a file that
/// names a folder in it.
fn common_folder(git: &Path) -> PathBuf {
    let shared = || {
        let text = fs::read_to_string(git).ok()?;
        let own = git.parent()?.join(text.strip_prefix("gitdir:")?.trim());
        let shared = fs::read_to_string(own.join("commondir")).ok()?;
        Some(own.join(shared.trim()))
    };
    shared().unwrap_or_else(|| git.to_owned())
}

impl Checkpoints {
    /// `root` and `home` must have their links resolved. `None` if the folder is not one project,
    /// but holds all files of a user or of a disk.
    pub fn new(home: &Path, root: &Path) -> Option<Self> {
        if home.starts_with(root) || root.parent().is_none() {
            return None;
        }
        let top = root
            .ancestors()
            .find(|folder| folder.join(".git").exists())
            .filter(|top| !home.starts_with(top))
            .unwrap_or(root);
        // Two projects may share a store, because it finds files by their content.
        let name: String = top
            .to_string_lossy()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let start = name.len().saturating_sub(100);
        let store = home.join("checkpoints").join(&name[start..]);
        Some(Checkpoints {
            root: root.into(),
            top: top.into(),
            index: new_index(&store),
            exclude: common_folder(&top.join(".git"))
                .join("info")
                .join("exclude"),
            store,
        })
    }

    /// The folder that all paths start from.
    pub fn top(&self) -> &Path {
        &self.top
    }

    /// The same for the whole repository that the project is a part of.
    pub fn whole(&self) -> Self {
        self.at(&self.top)
    }

    /// The same for a copy of the repository in another folder.
    pub fn at(&self, folder: &Path) -> Self {
        Checkpoints {
            root: folder.into(),
            top: folder.into(),
            index: new_index(&self.store),
            store: self.store.clone(),
            exclude: self.exclude.clone(),
        }
    }

    /// Saves the files and returns the name of the copy.
    pub async fn save(&self) -> Result<String, String> {
        match tokio::time::timeout(TIME_LIMIT, self.save_now()).await {
            Ok(result) => result,
            Err(_) => {
                // Git was stopped, and leaves its lock behind.
                let _ = fs::remove_file(self.index.with_added_extension("lock"));
                let seconds = TIME_LIMIT.as_secs();
                Err(format!("it took longer than {seconds} seconds"))
            }
        }
    }

    async fn save_now(&self) -> Result<String, String> {
        self.create().await?;
        let folder = self.root.strip_prefix(&self.top).unwrap_or(&self.root);
        let folder = match folder.as_os_str().is_empty() {
            true => Path::new("."),
            false => folder,
        };
        let mut add = self.git(&["--literal-pathspecs", "add", "--all", "--"]);
        add.arg(folder);
        run(add, None).await?;
        let tree = run(self.git(&["write-tree"]), None).await?;
        Ok(String::from_utf8_lossy(&tree).trim().to_owned())
    }

    /// Brings the files back to a copy. Files that are not part of any copy stay as they are.
    pub async fn restore(&self, tree: &str) -> Result<Restored, String> {
        if tree.is_empty() || !tree.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err("the copy has an invalid name".into());
        }
        let before = self.save().await?;
        let files = self.change(&before, tree).await?;
        let shown = |path: String| paths::display(&self.root, &self.top.join(path));
        Ok(Restored {
            files: files.into_iter().map(shown).collect(),
            before,
        })
    }

    /// The files that differ between two copies.
    async fn differences(&self, before: &str, after: &str) -> Result<Vec<Difference>, String> {
        let compare = ["diff-tree", "-r", "-z", "--no-renames", before, after];
        let changes = run(self.git(&compare), None).await?;
        let changes = String::from_utf8(changes)
            .map_err(|_| "a changed file has a name that is not valid Unicode".to_owned())?;
        let mut found = Vec::new();
        let mut fields = changes.split('\0');
        while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
            // `:100644 100755 <old> <new> M`
            let values: Vec<_> = change.trim_start_matches(':').split(' ').collect();
            let [old_mode, new_mode, old, new, _] = values[..] else {
                return Err("Git gave an unexpected answer".into());
            };
            // Repositories inside the project are not saved.
            if old_mode == "160000" || new_mode == "160000" {
                continue;
            }
            let entry = |mode: &str, object: &str| Entry {
                mode: mode.into(),
                object: object.into(),
            };
            found.push(Difference {
                path: path.into(),
                old: entry(old_mode, old),
                new: entry(new_mode, new),
            });
        }
        Ok(found)
    }

    /// Makes the files that differ between two copies the same as in the second one, and returns
    /// their paths. The folder must have been saved as the first one.
    pub async fn change(&self, before: &str, tree: &str) -> Result<Vec<String>, String> {
        let mut files = Vec::new();
        let mut write = Vec::new();
        for Difference { path, new, .. } in self.differences(before, tree).await? {
            if new.exists() {
                write.extend_from_slice(path.as_bytes());
                write.push(0);
            } else {
                self.remove(&path)
                    .map_err(|error| format!("cannot remove {path}: {error}"))?;
            }
            files.push(path);
        }
        run(self.git(&["read-tree", tree]), None).await?;
        if !write.is_empty() {
            let checkout = self.git(&["checkout-index", "--force", "--index", "-z", "--stdin"]);
            run(checkout, Some(write)).await?;
        }
        Ok(files)
    }

    /// Writes all files of a copy into a folder that is still empty.
    pub async fn fill(&self, tree: &str) -> Result<(), String> {
        run(self.git(&["read-tree", tree]), None).await?;
        let checkout = ["checkout-index", "--force", "--index", "--all"];
        run(self.git(&checkout), None).await?;
        Ok(())
    }

    /// What changed between two copies, in the form of a patch.
    pub async fn diff(&self, before: &str, after: &str) -> Result<String, String> {
        let compare = ["diff", "--no-color", "--no-ext-diff", "--no-textconv"];
        let mut compare = self.git(&compare);
        compare.args(["--no-renames", before, after, "--"]);
        let patch = run(compare, None).await?;
        Ok(String::from_utf8_lossy(&patch).into_owned())
    }

    /// Adds to `ours` what `theirs` changed, when both started from `base`. Files with conflicts
    /// get marks for them.
    pub async fn merge(&self, base: &str, ours: &str, theirs: &str) -> Result<Merged, String> {
        let known = self.differences(base, ours).await?.into_iter();
        let known: HashMap<_, _> = known.map(|change| (change.path, change.new)).collect();
        let mut files = Vec::new();
        let mut conflicts = Vec::new();
        let mut index = String::new();
        for Difference { path, old, new } in self.differences(base, theirs).await? {
            let entry = match known.get(&path) {
                None => new,
                Some(ours) if *ours == new => continue,
                Some(ours) if ours.is_file() && new.is_file() => {
                    let (object, fits) = self.merge_file(&old, ours, &new).await?;
                    if !fits {
                        conflicts.push(path.clone());
                    }
                    let mode = match new.mode == old.mode {
                        true => ours.mode.clone(),
                        false => new.mode,
                    };
                    Entry { mode, object }
                }
                // One of them removed what the other one changed.
                Some(_) => {
                    conflicts.push(path.clone());
                    new
                }
            };
            index.push_str(&format!("{} {}\t{path}\0", entry.mode, entry.object));
            files.push(path);
        }
        // This is about the store only, not about the files.
        let work = self.whole();
        run(work.git(&["read-tree", ours]), None).await?;
        let update = work.git(&["update-index", "-z", "--index-info"]);
        run(update, Some(index.into_bytes())).await?;
        let tree = run(work.git(&["write-tree"]), None).await?;
        Ok(Merged {
            tree: String::from_utf8_lossy(&tree).trim().to_owned(),
            files,
            conflicts,
        })
    }

    /// Returns the merged content, and whether everything fits.
    async fn merge_file(
        &self,
        base: &Entry,
        ours: &Entry,
        theirs: &Entry,
    ) -> Result<(String, bool), String> {
        let folder = tempfile::tempdir().map_err(|error| error.to_string())?;
        for (name, entry) in [("ours", ours), ("base", base), ("theirs", theirs)] {
            let content = match entry.is_file() {
                true => run(self.git(&["cat-file", "blob", &entry.object]), None).await?,
                false => Vec::new(),
            };
            fs::write(folder.path().join(name), content).map_err(|error| error.to_string())?;
        }
        let mut merge = self.git(&["merge-file", "--stdout", "--quiet"]);
        merge.args([
            "-L",
            "in the project now",
            "-L",
            "before",
            "-L",
            "your change",
        ]);
        merge.args(["ours", "base", "theirs"].map(|name| folder.path().join(name)));
        let output = merge.stdin(Stdio::null()).kill_on_drop(true).output();
        let output = output.await.map_err(|error| error.to_string())?;
        // This is the number of conflicts, or an error, such as for a file that is not text.
        match output.status.code() {
            Some(code @ 0..=127) => {
                let write = self.git(&["hash-object", "-w", "--stdin"]);
                let object = run(write, Some(output.stdout)).await?;
                let object = String::from_utf8_lossy(&object).trim().to_owned();
                Ok((object, code == 0))
            }
            _ => Ok((theirs.object.clone(), false)),
        }
    }

    /// Removes a file, and the folders that are empty without it.
    fn remove(&self, path: &str) -> io::Result<()> {
        let path = self.top.join(path);
        let Some(parent) = path.parent() else {
            return Ok(());
        };
        // A folder could have become a link to somewhere else.
        if !paths::canonical(parent)?.starts_with(&self.root) {
            return Err(io::Error::other("it is no longer inside the project"));
        }
        fs::remove_file(&path)?;
        for folder in parent.ancestors() {
            if folder == self.root || fs::remove_dir(folder).is_err() {
                break;
            }
        }
        Ok(())
    }

    async fn create(&self) -> Result<(), String> {
        if self.store.join("info").join("attributes").exists() {
            return Ok(());
        }
        fs::create_dir_all(&self.store).map_err(|error| error.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let private = fs::Permissions::from_mode(0o700);
            fs::set_permissions(&self.store, private).map_err(|error| error.to_string())?;
        }
        let mut init = self.git(&["init", "--quiet"]);
        init.env_remove("GIT_INDEX_FILE");
        run(init, None).await?;
        let info = self.store.join("info");
        fs::create_dir_all(&info)
            .and_then(|()| fs::write(info.join("attributes"), ATTRIBUTES))
            .map_err(|error| error.to_string())
    }

    fn git(&self, args: &[&str]) -> Command {
        let mut command = Command::new("git");
        // Settings from elsewhere could change files, or run programs.
        for (name, _) in env::vars_os() {
            if name.to_string_lossy().starts_with("GIT_") {
                command.env_remove(name);
            }
        }
        command
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.store.join("no-config"))
            .env("GIT_DIR", &self.store)
            .env("GIT_WORK_TREE", &self.top)
            .env("GIT_INDEX_FILE", &self.index);
        for setting in [
            "core.autocrlf=false",
            "core.safecrlf=false",
            "core.fsmonitor=false",
            "core.longpaths=true",
            "advice.addEmbeddedRepo=false",
        ] {
            command.args(["-c", setting]);
        }
        command
            .arg("-c")
            .arg(format!("core.excludesFile={}", self.exclude.display()));
        command.args(args).current_dir(&self.top);
        command
    }
}

impl Drop for Checkpoints {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.index);
    }
}

fn new_index(store: &Path) -> PathBuf {
    store.join(format!("index-{}", pony_protocol::new_id()))
}

pub(crate) async fn run(
    mut command: impl BorrowMut<Command>,
    input: Option<Vec<u8>>,
) -> Result<Vec<u8>, String> {
    let command = command.borrow_mut();
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // The user's Ctrl+C is meant for Pony.
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command.spawn().map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => "Git is not installed".to_owned(),
        _ => format!("cannot start Git: {error}"),
    })?;
    let mut stdin = child.stdin.take();
    let feed = async {
        if let (Some(mut stdin), Some(input)) = (stdin.take(), input) {
            let _ = stdin.write_all(&input).await;
        }
    };
    let (output, ()) = tokio::join!(child.wait_with_output(), feed);
    let output = output.map_err(|error| error.to_string())?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let message = String::from_utf8_lossy(&output.stderr);
    Err(format!("Git said: {}", message.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        root: PathBuf,
    }

    fn fixture() -> Fixture {
        let dir = tempfile::tempdir().unwrap();
        let base = paths::canonical(dir.path()).unwrap();
        let (home, root) = (base.join("home"), base.join("project"));
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&root).unwrap();
        Fixture {
            _dir: dir,
            home,
            root,
        }
    }

    #[tokio::test]
    async fn files_come_back_byte_for_byte() {
        let f = fixture();
        let file = |name: &str| f.root.join(name);
        fs::write(file(".gitattributes"), "* text=auto eol=lf\n").unwrap();
        fs::write(file(".gitignore"), "ignored\n").unwrap();
        fs::write(file("mixed.txt"), "a\r\nb\n").unwrap();
        fs::write(file("gone.txt"), "x").unwrap();
        fs::write(file("ignored"), "1").unwrap();
        let checkpoints = Checkpoints::new(&f.home, &f.root).unwrap();
        let first = checkpoints.save().await.unwrap();

        fs::write(file("mixed.txt"), "changed").unwrap();
        fs::write(file("ignored"), "2").unwrap();
        fs::remove_file(file("gone.txt")).unwrap();
        fs::create_dir_all(file("new/deep")).unwrap();
        fs::write(file("new/deep/ä.txt"), "y").unwrap();
        let mut restored = checkpoints.restore(&first).await.unwrap();
        restored.files.sort();
        assert_eq!(restored.files, ["gone.txt", "mixed.txt", "new/deep/ä.txt"]);
        assert_eq!(fs::read(file("mixed.txt")).unwrap(), b"a\r\nb\n");
        assert_eq!(fs::read(file("gone.txt")).unwrap(), b"x");
        assert_eq!(fs::read(file("ignored")).unwrap(), b"2");
        assert!(!file("new").exists() && f.root.exists());

        // An undo can be undone.
        checkpoints.restore(&restored.before).await.unwrap();
        assert_eq!(fs::read(file("mixed.txt")).unwrap(), b"changed");
        assert!(file("new/deep/ä.txt").exists() && !file("gone.txt").exists());
    }

    #[tokio::test]
    async fn a_folder_in_a_repository_follows_its_ignore_files() {
        let f = fixture();
        let app = f.root.join("app");
        fs::create_dir_all(f.root.join(".git").join("info")).unwrap();
        fs::create_dir_all(&app).unwrap();
        fs::write(f.root.join(".gitignore"), "target\n").unwrap();
        fs::write(f.root.join("other.txt"), "1").unwrap();
        fs::write(app.join("a.txt"), "1").unwrap();
        fs::write(app.join("target"), "1").unwrap();
        let checkpoints = Checkpoints::new(&f.home, &app).unwrap();
        let first = checkpoints.save().await.unwrap();
        for file in ["other.txt", "app/a.txt", "app/target"] {
            fs::write(f.root.join(file), "2").unwrap();
        }
        let restored = checkpoints.restore(&first).await.unwrap();
        assert_eq!(restored.files, ["a.txt"]);
        assert_eq!(fs::read(app.join("a.txt")).unwrap(), b"1");
        assert_eq!(fs::read(f.root.join("other.txt")).unwrap(), b"2");
    }

    #[test]
    fn a_folder_with_everything_is_not_saved() {
        let f = fixture();
        let above = f.home.parent().unwrap();
        assert!(Checkpoints::new(&f.home, above).is_none());
        assert!(Checkpoints::new(&f.home, Path::new("/")).is_none());
    }
}

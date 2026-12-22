//! Copies of the project's files, for undoing a turn.
//!
//! They are kept in a Git store of Poney's own, so the project's history and index are never
//! touched. Files that the project's `.gitignore` names are not saved.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

use poney_tools::paths;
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
}

/// What an undo did.
#[derive(Debug)]
pub struct Restored {
    /// The files that changed, as paths in the project.
    pub files: Vec<String>,
    /// The files as they were just before.
    pub before: String,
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
            index: store.join(format!("index-{}", poney_protocol::new_id())),
            store,
        })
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
        let compare = ["diff-tree", "-r", "-z", "--no-renames", &before, tree];
        let changes = run(self.git(&compare), None).await?;
        let changes = String::from_utf8(changes)
            .map_err(|_| "a changed file has a name that is not valid Unicode".to_owned())?;

        let mut files = Vec::new();
        let mut write = Vec::new();
        let mut fields = changes.split('\0');
        while let (Some(change), Some(path)) = (fields.next(), fields.next()) {
            // `:100644 100755 <old> <new> M`
            let (_, new_mode) = change.split_once(' ').unwrap_or_default();
            let new_mode = new_mode.split(' ').next().unwrap_or_default();
            // Repositories inside the project are not saved.
            if change.starts_with(":160000") || new_mode == "160000" {
                continue;
            }
            files.push(path);
            if new_mode == "000000" {
                self.remove(path)
                    .map_err(|error| format!("cannot remove {path}: {error}"))?;
            } else {
                write.extend_from_slice(path.as_bytes());
                write.push(0);
            }
        }
        run(self.git(&["read-tree", tree]), None).await?;
        if !write.is_empty() {
            let checkout = self.git(&["checkout-index", "--force", "--index", "-z", "--stdin"]);
            run(checkout, Some(write)).await?;
        }
        let shown = |path: &str| paths::display(&self.root, &self.top.join(path));
        Ok(Restored {
            files: files.into_iter().map(shown).collect(),
            before,
        })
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
        let exclude = self.top.join(".git").join("info").join("exclude");
        command
            .arg("-c")
            .arg(format!("core.excludesFile={}", exclude.display()));
        command.args(args).current_dir(&self.top);
        command
    }
}

impl Drop for Checkpoints {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.index);
    }
}

async fn run(mut command: Command, input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    // The user's Ctrl+C is meant for Poney.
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

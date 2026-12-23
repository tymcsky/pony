//! Copies of the project in which agents work at the same time without touching each other's files.
//!
//! In a Git repository a copy is a worktree of it, so `git diff` and `git log` work there. It
//! starts with the project's files as they are now, also those that were never committed. What an
//! agent changed is merged into the project once it is done.
//!
//! A chat can have such a copy too. It keeps it until the chat is archived, has a branch of its own
//! in it, and its changes get into the project when the user wants that.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, SystemTime},
};

use pony_tools::paths;
use tokio::process::Command;

use crate::{Checkpoints, checkpoints::run};

/// Copies with changes that never reached the project are kept this long.
const KEEP: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// In the folder of a copy, this says that it belongs to a chat.
const OF_CHAT: &str = "chat";
/// In a project, this names files that a chat needs in its copy although Git ignores them. It has
/// the form of a `.gitignore`, and other tools read it too.
const INCLUDE: &str = ".worktreeinclude";

pub struct Worktree {
    /// Holds the copy, and a file that names what it started from.
    folder: PathBuf,
    /// The project folder in the copy.
    pub root: PathBuf,
    copy: Checkpoints,
    project: Checkpoints,
    /// The files of the project when the copy was last the same.
    base: Mutex<String>,
}

/// What became of the changes in a copy.
#[derive(Debug)]
pub enum Merge {
    /// There are none.
    Nothing,
    /// The project changed in the same places. These files now have marks for that in the copy.
    Conflicts(Vec<String>),
    Ready(Changes),
}

/// Changes that fit into the project.
#[derive(Debug)]
pub struct Changes {
    /// The files, as paths from the top of the repository.
    pub files: Vec<String>,
    /// The files in the copy that this was made from.
    pub from_copy: String,
    before: String,
    after: String,
}

/// The copy of the project that a chat works in.
pub struct ProjectCopy {
    /// Names the copy. A session keeps it, and a branch of the session works in the same copy.
    pub id: String,
    pub project: PathBuf,
    pub files: Worktree,
}

impl ProjectCopy {
    /// Opens the copy with this identifier, or makes it. `project` must have its links resolved.
    pub async fn open(home: &Path, project: &Path, id: &str) -> Result<Self, String> {
        Ok(ProjectCopy {
            id: id.into(),
            project: project.into(),
            files: Worktree::open_for_chat(home, project, id).await?,
        })
    }
}

/// The folder for the copies. It is not in Pony's own folder, which agents must not change.
fn all(home: &Path) -> PathBuf {
    let mut name = home.file_name().unwrap_or_default().to_owned();
    name.push("-worktrees");
    home.with_file_name(name)
}

impl Worktree {
    /// Opens the copy of the agent with this identifier, or makes it. `root` must have its links
    /// resolved.
    pub async fn open(home: &Path, root: &Path, id: &str) -> Result<Self, String> {
        Self::open_as(home, root, id, false).await
    }

    /// The same for a chat.
    pub async fn open_for_chat(home: &Path, root: &Path, id: &str) -> Result<Self, String> {
        Self::open_as(home, root, id, true).await
    }

    async fn open_as(home: &Path, root: &Path, id: &str, chat: bool) -> Result<Self, String> {
        // Otherwise the permission check would not find the agent's files in its copy.
        let home = &paths::canonical(home).map_err(text)?;
        let project = Checkpoints::new(home, root);
        let project = project.ok_or("this folder is not one project")?.whole();
        let id: String = id.chars().filter(|c| *c != '-').collect();
        // Windows does not like long paths.
        let short = &id[id.len().saturating_sub(12)..];
        let folder = all(home).join(short);
        let branch = chat.then(|| format!("pony/{short}"));
        let top = folder.join(project.top().file_name().unwrap_or_default());
        let copy = project.at(&top);
        let sub = root.strip_prefix(project.top()).unwrap_or(Path::new(""));
        let root = match sub.as_os_str().is_empty() {
            true => top.clone(),
            false => top.join(sub),
        };
        let name = folder.join("base");
        let base = match fs::read_to_string(&name) {
            Ok(base) if top.is_dir() => {
                // The agent can have removed the folder that it works in.
                fs::create_dir_all(&root).map_err(text)?;
                base
            }
            // The copy can have work that is nowhere else, so it is not made again.
            Err(error) if error.kind() != io::ErrorKind::NotFound => {
                return Err(format!("cannot read {}: {error}", name.display()));
            }
            _ => {
                // A copy without the file was never finished, or not completely removed.
                if folder.exists() {
                    delete(&folder, &top, project.top()).await;
                    if folder.exists() {
                        let folder = folder.display();
                        return Err(format!("something still uses the old files in {folder}"));
                    }
                }
                let made = async {
                    let base = project.save().await?;
                    create(&folder, &top, project.top(), branch.as_deref()).await?;
                    copy.fill(&base).await?;
                    if chat {
                        include(project.top(), &top, &folder).await?;
                        fs::write(folder.join(OF_CHAT), "").map_err(text)?;
                    }
                    fs::create_dir_all(&root).map_err(text)?;
                    fs::write(&name, &base).map_err(text)?;
                    Ok(base)
                };
                match made.await {
                    Ok(base) => base,
                    Err(error) => {
                        delete(&folder, &top, project.top()).await;
                        return Err(error);
                    }
                }
            }
        };
        Ok(Worktree {
            folder,
            root,
            copy,
            project,
            base: Mutex::new(base),
        })
    }

    fn base(&self) -> String {
        // Another session can work in the same copy.
        let saved = fs::read_to_string(self.folder.join("base"));
        saved.unwrap_or_else(|_| self.base.lock().unwrap().clone())
    }

    fn set_base(&self, tree: &str) -> Result<(), String> {
        fs::write(self.folder.join("base"), tree).map_err(text)?;
        *self.base.lock().unwrap() = tree.into();
        Ok(())
    }

    /// Brings a copy without changes of its own up to date with the project. Returns whether it had
    /// none.
    pub async fn update(&self) -> Result<bool, String> {
        let now = self.copy.save().await?;
        if now != self.base() {
            return Ok(false);
        }
        let project = self.project.save().await?;
        self.copy.change(&now, &project).await?;
        self.set_base(&project)?;
        Ok(true)
    }

    /// Finds out what the changes in the copy would do to the project, as it is now.
    pub async fn merge(&self) -> Result<Merge, String> {
        let changed = self.copy.save().await?;
        let base = self.base();
        if changed == base {
            return Ok(Merge::Nothing);
        }
        let project = self.project.save().await?;
        let merged = self.project.merge(&base, &project, &changed).await?;
        if merged.conflicts.is_empty() && merged.files.is_empty() {
            self.copy.change(&changed, &project).await?;
            self.set_base(&project)?;
            return Ok(Merge::Nothing);
        }
        if !merged.conflicts.is_empty() {
            // From here on, only what the agent makes of them counts as its change.
            self.copy.change(&changed, &merged.tree).await?;
            self.set_base(&project)?;
            return Ok(Merge::Conflicts(merged.conflicts));
        }
        Ok(Merge::Ready(Changes {
            files: merged.files,
            from_copy: changed,
            before: project,
            after: merged.tree,
        }))
    }

    /// What the changes do, for the user.
    pub async fn diff(&self, changes: &Changes) -> Result<String, String> {
        self.project.diff(&changes.before, &changes.after).await
    }

    /// The path that a changed file has in the project.
    pub fn in_project(&self, file: &str) -> PathBuf {
        self.project.top().join(file)
    }

    /// Changes the project. The copy then has the same files.
    pub async fn apply(&self, changes: &Changes) -> Result<(), String> {
        self.project.change(&changes.before, &changes.after).await?;
        self.copy.change(&changes.from_copy, &changes.after).await?;
        self.set_base(&changes.after)
    }

    /// Removes the copy, unless it has changes that the project does not have. Returns whether it
    /// is gone.
    pub async fn close(&self) -> bool {
        if !self.copy.save().await.is_ok_and(|now| now == self.base()) {
            return false;
        }
        delete(&self.folder, self.copy.top(), self.project.top()).await;
        true
    }
}

/// Removes copies that were left behind long ago.
pub async fn clean_up(home: &Path) {
    let Ok(folders) = fs::read_dir(all(home)) else {
        return;
    };
    for folder in folders.flatten().map(|entry| entry.path()) {
        if folder.join(OF_CHAT).exists() {
            continue;
        }
        let changed = fs::metadata(folder.join("base")).or_else(|_| fs::metadata(&folder));
        let age = changed.and_then(|file| file.modified());
        let age = age.map(|time| SystemTime::now().duration_since(time).unwrap_or_default());
        if age.is_ok_and(|age| age > KEEP) {
            // Git forgets about it by itself.
            let _ = fs::remove_dir_all(folder);
        }
    }
}

fn text(error: io::Error) -> String {
    error.to_string()
}

async fn create(
    folder: &Path,
    top: &Path,
    project: &Path,
    branch: Option<&str>,
) -> Result<(), String> {
    let parent = folder.parent().unwrap_or(folder);
    fs::create_dir_all(folder).map_err(text)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(parent, fs::Permissions::from_mode(0o700)).map_err(text)?;
    }
    if project.join(".git").exists() {
        let mut add = git(project, parent);
        add.args(["worktree", "add", "--quiet", "--no-checkout"]);
        match branch {
            None => add.arg("--detach").arg(top),
            // The branch is still there if the chat had a copy before, and made commits in it.
            Some(branch) => {
                let name = format!("refs/heads/{branch}");
                let mut find = git(project, parent);
                find.args(["rev-parse", "--verify", "--quiet", &name]);
                match run(find, None).await {
                    Ok(_) => add.arg(top).arg(branch),
                    Err(_) => add.args(["-b", branch]).arg(top),
                }
            }
        };
        // This fails before the first commit, and then the copy has no history either.
        if run(add, None).await.is_ok() {
            let mut read = git(top, parent);
            run(read.args(["read-tree", "HEAD"]), None).await?;
        }
    }
    fs::create_dir_all(top).map_err(text)
}

/// Copies the files that the project names for this.
async fn include(project: &Path, top: &Path, folder: &Path) -> Result<(), String> {
    if !project.join(".git").exists() || !project.join(INCLUDE).is_file() {
        return Ok(());
    }
    let mut list = git(project, folder);
    list.args(["ls-files", "--others", "--ignored", "-z"]);
    let files = run(list.arg(format!("--exclude-from={INCLUDE}")), None).await?;
    let files = String::from_utf8_lossy(&files).into_owned();
    let (project, top) = (project.to_owned(), top.to_owned());
    let copy = move || {
        for file in files.split('\0').filter(|file| !file.is_empty()) {
            let (from, to) = (project.join(file), top.join(file));
            // A link could lead anywhere.
            if !fs::symlink_metadata(&from).is_ok_and(|file| file.is_file()) {
                continue;
            }
            fs::create_dir_all(to.parent().unwrap_or(&top)).map_err(text)?;
            fs::copy(&from, &to).map_err(|error| format!("cannot copy {file}: {error}"))?;
        }
        Ok(())
    };
    let copied = tokio::task::spawn_blocking(copy).await;
    copied.map_err(|error| error.to_string())?
}

async fn delete(folder: &Path, top: &Path, project: &Path) {
    // What is left without this file is not taken for a copy.
    let _ = fs::remove_file(folder.join("base"));
    if top.join(".git").exists() {
        let parent = folder.parent().unwrap_or(folder);
        let mut name = git(top, parent);
        name.args(["symbolic-ref", "--short", "HEAD"]);
        let branch = run(name, None).await.unwrap_or_default();
        let mut remove = git(project, parent);
        remove.args(["worktree", "remove", "--force", "--force"]);
        let _ = run(remove.arg(top), None).await;
        let branch = String::from_utf8_lossy(&branch).trim().to_owned();
        if branch.starts_with("pony/") {
            // Git keeps it if it has commits of its own.
            let mut forget = git(project, parent);
            forget.args(["branch", "--quiet", "-d", &branch]);
            let _ = run(forget, None).await;
        }
    }
    // Windows keeps files that are still in use. They go away with the old copies.
    let _ = fs::remove_dir_all(folder);
}

/// Git in the project's own repository. It must not run programs that the repository names.
fn git(folder: &Path, no_hooks: &Path) -> Command {
    let mut command = Command::new("git");
    for (name, _) in env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let mut hooks = std::ffi::OsString::from("core.hooksPath=");
    hooks.push(no_hooks.join("no-hooks"));
    command.arg("-c").arg(hooks);
    command.args(["-c", "core.fsmonitor=false", "-c", "core.longpaths=true"]);
    command.current_dir(folder);
    command
}

#[cfg(test)]
mod tests {
    use std::process;

    use super::*;

    struct Fixture {
        _dir: tempfile::TempDir,
        home: PathBuf,
        root: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let base = paths::canonical(dir.path()).unwrap();
            let (home, root) = (base.join("home"), base.join("project"));
            fs::create_dir_all(&home).unwrap();
            fs::create_dir_all(&root).unwrap();
            let lines: String = (1..=20).map(|n| format!("{n}\n")).collect();
            fs::write(root.join("a.txt"), lines).unwrap();
            fs::write(root.join("b.txt"), "b\n").unwrap();
            fs::write(root.join("c.txt"), "c\n").unwrap();
            Fixture {
                _dir: dir,
                home,
                root,
            }
        }

        fn git(&self, args: &[&str]) -> String {
            let mut git = process::Command::new("git");
            git.args(["-c", "user.name=a", "-c", "user.email=a@b"]);
            let output = git.args(args).current_dir(&self.root).output().unwrap();
            assert!(output.status.success(), "{output:?}");
            String::from_utf8(output.stdout).unwrap()
        }

        async fn open(&self, id: &str) -> Worktree {
            Worktree::open(&self.home, &self.root, id).await.unwrap()
        }
    }

    fn read(root: &Path, name: &str) -> String {
        fs::read_to_string(root.join(name)).unwrap()
    }

    fn replace(root: &Path, name: &str, old: &str, new: &str) {
        let text = read(root, name).replace(old, new);
        fs::write(root.join(name), text).unwrap();
    }

    async fn ready(copy: &Worktree) -> Changes {
        match copy.merge().await.unwrap() {
            Merge::Ready(changes) => changes,
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn a_copy_keeps_its_work_if_it_cannot_be_opened() {
        let f = Fixture::new();
        f.git(&["init", "-q"]);
        let sub = f.root.join("sub");
        fs::create_dir(&sub).unwrap();
        fs::write(sub.join("d.txt"), "d\n").unwrap();
        let copy = Worktree::open(&f.home, &sub, "agent").await.unwrap();
        fs::write(copy.root.join("../a.txt"), "new\n").unwrap();
        fs::remove_dir_all(&copy.root).unwrap();
        let copy = Worktree::open(&f.home, &sub, "agent").await.unwrap();
        assert_eq!(read(&copy.root, "../a.txt"), "new\n");

        let base = copy.folder.join("base");
        let tree = fs::read(&base).unwrap();
        fs::write(&base, b"\xff").unwrap();
        assert!(Worktree::open(&f.home, &sub, "agent").await.is_err());
        fs::write(&base, tree).unwrap();
        let copy = Worktree::open(&f.home, &sub, "agent").await.unwrap();
        assert_eq!(read(&copy.root, "../a.txt"), "new\n");
    }

    #[tokio::test]
    async fn two_copies_come_together_in_the_project() {
        let f = Fixture::new();
        f.git(&["init", "-q"]);
        fs::write(f.root.join(".gitignore"), "target\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "first"]);
        // The copies also get what is not committed, but not what Git ignores.
        fs::write(f.root.join("b.txt"), "b2\r\n").unwrap();
        fs::write(f.root.join("new.txt"), "new\n").unwrap();
        fs::write(f.root.join("target"), "x").unwrap();
        let status = f.git(&["status", "--porcelain"]);
        let (one, two) = (f.open("agent-one").await, f.open("agent-two").await);
        assert_eq!(read(&one.root, "b.txt"), "b2\r\n");
        assert!(one.root.join("new.txt").exists() && !one.root.join("target").exists());
        assert!(matches!(one.merge().await.unwrap(), Merge::Nothing));

        replace(&one.root, "a.txt", "2\n3\n", "2\nthree\n");
        fs::remove_file(one.root.join("c.txt")).unwrap();
        replace(&two.root, "a.txt", "18\n", "eighteen\n");
        fs::create_dir(two.root.join("deep")).unwrap();
        fs::write(two.root.join("deep/d.txt"), "d").unwrap();
        assert!(!read(&f.root, "a.txt").contains("three"));
        let first = ready(&one).await;
        let second = ready(&two).await;
        assert!(one.diff(&first).await.unwrap().contains("+three"));
        assert_eq!(first.files, ["a.txt", "c.txt"]);
        one.apply(&first).await.unwrap();
        // The second one was worked out for the project as it was before.
        assert_eq!(second.files, ["a.txt", "deep/d.txt"]);
        let second = ready(&two).await;
        two.apply(&second).await.unwrap();
        let text = read(&f.root, "a.txt");
        assert!(text.contains("three") && text.contains("eighteen"));
        assert!(!f.root.join("c.txt").exists() && f.root.join("deep/d.txt").exists());
        assert_eq!(read(&f.root, "b.txt"), "b2\r\n");
        assert!(
            f.git(&["status", "--porcelain"])
                .contains(status.lines().next().unwrap())
        );

        // A copy that goes on has the work of the other one.
        assert!(one.update().await.unwrap());
        assert!(read(&one.root, "a.txt").contains("eighteen"));
        for copy in [&one, &two] {
            copy.close().await;
            assert!(!copy.folder.exists());
        }
        assert_eq!(f.git(&["worktree", "list"]).lines().count(), 1);
    }

    #[tokio::test]
    async fn a_chat_has_a_branch_and_the_files_that_it_needs() {
        let f = Fixture::new();
        f.git(&["init", "-q"]);
        fs::write(f.root.join(".gitignore"), ".env\ntarget\n").unwrap();
        fs::write(f.root.join(".worktreeinclude"), ".env\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "first"]);
        fs::write(f.root.join(".env"), "KEY=1").unwrap();
        fs::write(f.root.join("target"), "x").unwrap();
        let open = async || {
            Worktree::open_for_chat(&f.home, &f.root, "chat")
                .await
                .unwrap()
        };

        let copy = open().await;
        assert_eq!(read(&copy.root, ".env"), "KEY=1");
        assert!(!copy.root.join("target").exists());
        assert!(f.git(&["branch"]).contains("pony/chat"));
        // It is not old, whatever its age.
        assert!(copy.folder.join(OF_CHAT).exists());
        fs::write(copy.root.join("b.txt"), "chat\n").unwrap();
        assert!(!copy.close().await);
        let changes = ready(&copy).await;
        copy.apply(&changes).await.unwrap();
        assert!(copy.close().await && !copy.folder.exists());
        assert!(!f.git(&["branch"]).contains("pony/chat"));

        // The chat can go on later, and commits outlive its copy.
        let copy = open().await;
        assert_eq!(read(&copy.root, "b.txt"), "chat\n");
        let mut commit = process::Command::new("git");
        commit.args(["-c", "user.name=a", "-c", "user.email=a@b"]);
        commit.args(["commit", "-qam", "second"]);
        assert!(commit.current_dir(&copy.root).status().unwrap().success());
        assert!(copy.close().await);
        assert!(
            f.git(&["log", "-1", "--format=%s", "pony/chat"])
                .contains("second")
        );
        open().await;
        assert!(f.git(&["worktree", "list"]).contains("[pony/chat]"));
    }

    #[tokio::test]
    async fn conflicts_are_solved_in_the_copy() {
        let f = Fixture::new();
        let copy = f.open("agent").await;
        replace(&copy.root, "a.txt", "5\n6\n", "5\nagent\n");
        replace(&copy.root, "b.txt", "b", "agent");
        fs::write(copy.root.join("c.txt"), "same\n").unwrap();
        fs::write(f.root.join("c.txt"), "same\n").unwrap();
        replace(&f.root, "a.txt", "5\n6\n", "5\nproject\n");
        fs::remove_file(f.root.join("b.txt")).unwrap();
        let Merge::Conflicts(files) = copy.merge().await.unwrap() else {
            panic!("there is a conflict");
        };
        assert_eq!(files, ["a.txt", "b.txt"]);
        let marked = read(&copy.root, "a.txt");
        assert!(
            marked.contains("<<<<<<<") && marked.contains("agent") && marked.contains("project")
        );
        assert!(!read(&f.root, "a.txt").contains("<<<<<<<"));

        // It is still there after a restart.
        drop(copy);
        let copy = f.open("agent").await;
        replace(&f.root, "a.txt", "project", "both");
        fs::copy(f.root.join("a.txt"), copy.root.join("a.txt")).unwrap();
        copy.close().await;
        let changes = ready(&copy).await;
        assert_eq!(changes.files, ["b.txt"]);
        copy.apply(&changes).await.unwrap();
        assert_eq!(read(&f.root, "b.txt"), "agent\n");
        assert!(matches!(copy.merge().await.unwrap(), Merge::Nothing));
    }

    #[tokio::test]
    async fn a_part_of_a_repository_stays_a_part() {
        let f = Fixture::new();
        f.git(&["init", "-q"]);
        let app = f.root.join("app");
        fs::create_dir(&app).unwrap();
        fs::write(app.join("x.txt"), "x").unwrap();
        // There is no commit yet, so this copy has no history.
        let copy = Worktree::open(&f.home, &app, "agent").await.unwrap();
        assert!(copy.root.ends_with("project/app"));
        assert_eq!(read(&copy.root, "../b.txt"), "b\n");
        fs::write(copy.root.join("x.txt"), "y").unwrap();
        let changes = ready(&copy).await;
        assert_eq!(copy.in_project(&changes.files[0]), app.join("x.txt"));
        copy.apply(&changes).await.unwrap();
        assert_eq!(read(&app, "x.txt"), "y");
    }
}

//! The repository on this computer.

use std::{
    env,
    path::{Path, PathBuf},
    time::Duration,
};

use pony_tools::paths;
use tokio::process::Command;

const LIMIT: Duration = Duration::from_secs(30);
/// For what talks to a server.
const LONG_LIMIT: Duration = Duration::from_secs(180);

/// A folder in a Git repository.
pub struct Local {
    pub folder: PathBuf,
}

impl Local {
    /// The hooks of the project do not run, because the agent can change some of them, and nobody
    /// has approved that they run outside the sandbox. The checks on GitHub still find mistakes.
    async fn run(&self, args: &[&str], limit: Duration) -> Result<std::process::Output, String> {
        let mut command = Command::new("git");
        // A variable from elsewhere could point to another repository.
        for (name, _) in env::vars_os() {
            let text = name.to_string_lossy();
            if text.starts_with("GIT_") && !text.starts_with("GIT_SSH") {
                command.env_remove(name);
            }
        }
        command
            .current_dir(&self.folder)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true")
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(["-c", "core.fsmonitor=false", "-c", "core.quotePath=false"])
            .args(args);
        crate::run(command, "Git", limit).await
    }

    async fn git_within(&self, args: &[&str], limit: Duration) -> Result<String, String> {
        let output = self.run(args, limit).await?;
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).trim_end().into()),
            false => {
                let error = String::from_utf8_lossy(&output.stderr);
                Err(format!("Git failed: {}", error.trim()))
            }
        }
    }

    pub async fn git(&self, args: &[&str]) -> Result<String, String> {
        self.git_within(args, LIMIT).await
    }

    /// `None` if no branch is checked out, or if there is no repository.
    pub async fn branch(&self) -> Option<String> {
        let name = self.git(&["symbolic-ref", "--quiet", "--short", "HEAD"]);
        name.await.ok().filter(|name| !name.is_empty())
    }

    pub async fn head(&self) -> Option<String> {
        self.git(&["rev-parse", "--verify", "--quiet", "HEAD"])
            .await
            .ok()
    }

    /// The remote that the branch is pushed to, with its repository on GitHub.
    pub async fn remote(&self, branch: &str) -> Option<(String, String)> {
        let key = format!("branch.{branch}.remote");
        let own = self.git(&["config", "--get", &key]).await.ok();
        for remote in own.iter().map(String::as_str).chain(["origin"]) {
            // The settings of Git can replace an address by another one, in either direction.
            let written = format!("remote.{remote}.url");
            for args in [
                &["config", "--get", &written][..],
                &["remote", "get-url", "--push", remote],
            ] {
                if let Ok(url) = self.git(args).await
                    && let Some(repository) = repository(&url)
                {
                    return Some((remote.into(), repository));
                }
            }
        }
        None
    }

    /// Whether nothing is changed that is not committed.
    pub async fn is_clean(&self) -> Result<bool, String> {
        Ok(self.git(&["status", "--porcelain"]).await?.is_empty())
    }

    /// The first changed file that usually holds secrets.
    pub async fn secret(&self) -> Result<Option<String>, String> {
        let changed = ["diff", "--name-only", "--diff-filter=d", "-z", "HEAD"];
        let new = ["ls-files", "--others", "--exclude-standard", "-z", ":/"];
        let files = self.git(&changed).await? + "\0" + &self.git(&new).await?;
        let mut files = files.split('\0').filter(|file| !file.is_empty());
        let found = files.find(|file| paths::is_sensitive(Path::new(file)));
        Ok(found.map(String::from))
    }

    pub async fn contains(&self, commit: &str) -> bool {
        self.git(&["merge-base", "--is-ancestor", commit, "HEAD"])
            .await
            .is_ok()
    }

    pub async fn commit_all(&self, message: &str) -> Result<(), String> {
        self.git(&["add", "--all", ":/"]).await?;
        self.git(&["commit", "--quiet", "--message", message])
            .await?;
        Ok(())
    }

    /// Never overwrites what somebody else has pushed.
    pub async fn push(&self, remote: &str, branch: &str) -> Result<(), String> {
        let to = format!("HEAD:refs/heads/{branch}");
        self.git_within(&["push", "--quiet", remote, &to], LONG_LIMIT)
            .await?;
        Ok(())
    }

    /// Merges a branch without a commit. Returns the files with conflicts.
    pub async fn merge(&self, remote: &str, branch: &str) -> Result<Vec<String>, String> {
        let from = format!("refs/heads/{branch}");
        self.git_within(&["fetch", "--quiet", remote, &from], LONG_LIMIT)
            .await?;
        let args = ["merge", "--no-ff", "--no-commit", "--quiet", "FETCH_HEAD"];
        let Err(error) = self.git(&args).await else {
            return Ok(Vec::new());
        };
        let files = self
            .git(&["diff", "--name-only", "--diff-filter=U", "-z"])
            .await?;
        let files: Vec<_> = files.split_terminator('\0').map(String::from).collect();
        match files.is_empty() {
            true => Err(error),
            false => Ok(files),
        }
    }

    pub async fn is_merging(&self) -> bool {
        self.git(&["rev-parse", "--verify", "--quiet", "MERGE_HEAD"])
            .await
            .is_ok()
    }

    pub async fn abort_merge(&self) -> Result<(), String> {
        self.git(&["merge", "--abort"]).await.map(drop)
    }

    /// The first of these files, named from the top of the repository, that still has the marks of a
    /// conflict.
    pub async fn unresolved(&self, files: &[String]) -> Option<String> {
        let top = self.git(&["rev-parse", "--show-toplevel"]).await.ok()?;
        let has_marks = |file: &&String| {
            let text = std::fs::read(PathBuf::from(&top).join(file)).unwrap_or_default();
            let text = String::from_utf8_lossy(&text);
            text.lines()
                .any(|line| line.starts_with("<<<<<<< ") || line.starts_with(">>>>>>> "))
        };
        files.iter().find(has_marks).cloned()
    }
}

/// The `owner/name` in the address of a repository on github.com.
fn repository(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = match url.split_once("://") {
        Some((_, rest)) => rest.split_once('/'),
        None => url.split_once(':'),
    };
    let (host, path) = rest?;
    let host = host.rsplit('@').next()?;
    let host = host.split(':').next()?.to_ascii_lowercase();
    if !["github.com", "www.github.com", "ssh.github.com"].contains(&&*host) {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let (owner, name) = path.split_once('/')?;
    let is_name = |text: &str| {
        let fits = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
        !text.is_empty() && !text.starts_with('.') && text.chars().all(fits)
    };
    (is_name(owner) && is_name(name)).then(|| format!("{owner}/{name}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_are_found_in_addresses() {
        for url in [
            "https://github.com/ann/map.git",
            "https://token@github.com/ann/map",
            "git@github.com:ann/map.git",
            "ssh://git@github.com/ann/map.git",
            "ssh://git@ssh.github.com:443/ann/map.git",
        ] {
            assert_eq!(repository(url).as_deref(), Some("ann/map"), "{url}");
        }
        for url in [
            "https://gitlab.com/ann/map.git",
            "https://github.com.example.com/ann/map",
            "https://github.com/ann/../map",
            "https://github.com/ann/map?x=1",
            "C:\\code\\map",
            "/srv/github.com/ann/map",
        ] {
            assert_eq!(repository(url), None, "{url}");
        }
    }
}

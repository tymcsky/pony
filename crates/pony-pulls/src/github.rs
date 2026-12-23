//! What GitHub knows, through the user's `gh`.

use std::{path::PathBuf, time::Duration};

use pony_protocol::daemon::{Check, CheckState, PullRequest, PullState};
use serde_json::{Value, json};
use tokio::process::Command;

const LIMIT: Duration = Duration::from_secs(60);
/// How many entries GitHub returns at once, and how many times Pony asks for more.
const PAGE: usize = 100;
const MAX_PAGES: usize = 10;

const NO_GH: &str = "To follow pull requests, Pony needs the GitHub CLI. Install it from \
                     https://cli.github.com, and run `gh auth login`.";
const NO_LOGIN: &str = "The GitHub CLI is not signed in. Run `gh auth login`.";

pub struct GitHub {
    pub folder: PathBuf,
    /// The program to ask, which is `gh`.
    pub program: PathBuf,
}

/// The repositories of a project.
#[derive(Clone, Debug)]
pub struct Repository {
    /// The remote on this computer that the branch is pushed to.
    pub remote: String,
    /// What that remote is on GitHub, as `owner/name`.
    pub name: String,
    pub main: String,
    /// Where pull requests can go: the repository itself, and the one that it is a fork of.
    targets: Vec<Target>,
}

#[derive(Clone, Debug)]
struct Target {
    name: String,
    method: &'static str,
}

/// A pull request at one moment.
#[derive(Clone, Debug)]
pub struct Snapshot {
    pub pull: PullRequest,
    /// The repository that it goes into, and how to merge there.
    pub target: String,
    pub method: &'static str,
    /// The branch that it comes from.
    pub branch: String,
    /// The commit that the checks belong to.
    pub head: String,
    pub failed: Vec<FailedCheck>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FailedCheck {
    pub name: String,
    /// The job of GitHub Actions that has a log.
    pub job: Option<u64>,
    /// What the check says about itself.
    pub summary: String,
}

/// Something that a person wrote about a pull request.
#[derive(Clone, Debug, PartialEq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    /// The file and line it is about.
    pub place: Option<String>,
    pub text: String,
    /// Whether it is about the commit that is the latest one now.
    pub is_current: bool,
}

impl GitHub {
    async fn gh(&self, args: &[&str]) -> Result<String, String> {
        let mut command = Command::new(&self.program);
        command
            .current_dir(&self.folder)
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("NO_COLOR", "1")
            .args(["api", "--hostname", "github.com"])
            .args(args);
        let output = crate::run(command, "The GitHub CLI", LIMIT).await;
        let output = output.map_err(|error| match error.ends_with("is not installed.") {
            true => NO_GH.to_owned(),
            false => error,
        })?;
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        if output.status.code() == Some(4) {
            return Err(NO_LOGIN.into());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        let error = error.lines().next().unwrap_or_default().trim();
        let error = error.strip_prefix("gh: ").unwrap_or(error);
        Err(format!("GitHub answered: {error}"))
    }

    async fn get(&self, path: &str) -> Result<Value, String> {
        let text = self.gh(&[path]).await?;
        serde_json::from_str(&text).map_err(|_| "GitHub's answer makes no sense.".into())
    }

    /// All entries of a list. `field` names it if it is inside of something else.
    async fn list(&self, path: &str, field: Option<&str>) -> Result<Vec<Value>, String> {
        let mut all = Vec::new();
        for page in 1..=MAX_PAGES {
            let sign = if path.contains('?') { '&' } else { '?' };
            let path = format!("{path}{sign}per_page={PAGE}&page={page}");
            let mut answer = self.get(&path).await?;
            let list = match field {
                Some(field) => answer[field].take(),
                None => answer,
            };
            let Value::Array(list) = list else {
                return Err("GitHub's answer makes no sense.".into());
            };
            let is_last = list.len() < PAGE;
            all.extend(list);
            if is_last {
                return Ok(all);
            }
        }
        // To leave out a check that failed would be worse than to stop.
        Err("This pull request has more checks or comments than Pony can follow.".into())
    }

    pub async fn repository(&self, remote: String, name: &str) -> Result<Repository, String> {
        let own = self.get(&format!("repos/{name}")).await?;
        let mut targets = vec![target(&own)];
        if own["fork"] == true && own["parent"].is_object() {
            // The short form in there does not say how to merge.
            let parent = format!("repos/{}", text(&own["parent"]["full_name"]));
            targets.push(target(&self.get(&parent).await?));
        }
        Ok(Repository {
            remote,
            name: text(&own["full_name"]),
            main: text(&own["default_branch"]),
            targets,
        })
    }

    /// The open pull request of a branch, or else the one that ended with the commit `head`.
    pub async fn find(
        &self,
        repository: &Repository,
        branch: &str,
        head: &str,
    ) -> Result<Option<Snapshot>, String> {
        let owner = repository.name.split('/').next().unwrap_or_default();
        let filter = encode(&format!("{owner}:{branch}"));
        let mut ended = None;
        for target in &repository.targets {
            let path = format!(
                "repos/{}/pulls?state=all&head={filter}&per_page=30",
                target.name
            );
            let found = self.get(&path).await?;
            let own = found.as_array().into_iter().flatten().filter(|pull| {
                let from = pull["head"]["repo"]["full_name"].as_str().unwrap_or("");
                from.eq_ignore_ascii_case(&repository.name) && pull["head"]["ref"] == branch
            });
            for pull in own {
                if pull["state"] == "open" {
                    let number = pull["number"].as_u64().unwrap_or_default();
                    return self.look(target, number).await.map(Some);
                }
                if ended.is_none() && pull["head"]["sha"] == head {
                    ended = Some(snapshot(target, pull, &[], &[], &[]));
                }
            }
        }
        Ok(ended)
    }

    async fn look(&self, target: &Target, number: u64) -> Result<Snapshot, String> {
        let name = &target.name;
        let pull = self.get(&format!("repos/{name}/pulls/{number}")).await?;
        let commit = format!("repos/{name}/commits/{}", text(&pull["head"]["sha"]));
        let (runs, statuses, reviews) = (
            format!("{commit}/check-runs"),
            format!("{commit}/status"),
            format!("repos/{name}/pulls/{number}/reviews"),
        );
        let (runs, statuses, reviews) = tokio::try_join!(
            self.list(&runs, Some("check_runs")),
            self.list(&statuses, Some("statuses")),
            self.list(&reviews, None),
        )?;
        Ok(snapshot(target, &pull, &runs, &statuses, &reviews))
    }

    /// What people with access to the repository wrote. Others can write anything there, so the
    /// agent never sees that.
    pub async fn comments(&self, snapshot: &Snapshot) -> Result<Vec<Comment>, String> {
        let Snapshot { pull, target, .. } = snapshot;
        let pulls = format!("repos/{target}/pulls/{}", pull.number);
        let (lines, reviews, talk) = (
            format!("{pulls}/comments"),
            format!("{pulls}/reviews"),
            format!("repos/{target}/issues/{}/comments", pull.number),
        );
        let (lines, reviews, talk) = tokio::try_join!(
            self.list(&lines, None),
            self.list(&reviews, None),
            self.list(&talk, None),
        )?;
        let of = |kind: &'static str, list: Vec<Value>| {
            let head = &snapshot.head;
            list.into_iter()
                .filter_map(move |value| comment(kind, &value, head))
        };
        let all = of("review", reviews)
            .chain(of("line", lines))
            .chain(of("talk", talk));
        Ok(all.collect())
    }

    pub async fn log(&self, snapshot: &Snapshot, job: u64) -> Result<String, String> {
        let path = format!("repos/{}/actions/jobs/{job}/logs", snapshot.target);
        self.gh(&[&path]).await
    }

    /// Merges exactly the commit that was looked at.
    pub async fn merge(&self, snapshot: &Snapshot) -> Result<(), String> {
        let number = snapshot.pull.number;
        let path = format!("repos/{}/pulls/{number}/merge", snapshot.target);
        let sha = format!("sha={}", snapshot.head);
        let method = format!("merge_method={}", snapshot.method);
        let args = ["--method", "PUT", &path, "-f", &sha, "-f", &method];
        let answer = self.gh(&args).await?;
        let answer: Value = serde_json::from_str(&answer).unwrap_or(json!({}));
        match answer["merged"] == true {
            true => Ok(()),
            false => Err("GitHub did not merge it.".into()),
        }
    }
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

/// Writes a text for a query.
fn encode(text: &str) -> String {
    let mut result = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                result.push(byte.into());
            }
            byte => result.push_str(&format!("%{byte:02X}")),
        }
    }
    result
}

fn target(repository: &Value) -> Target {
    // GitHub only says what is allowed to people who may merge.
    let allows = |name: &str| repository[name].as_bool().unwrap_or(true);
    Target {
        name: text(&repository["full_name"]),
        method: if allows("allow_merge_commit") {
            "merge"
        } else if allows("allow_squash_merge") {
            "squash"
        } else {
            "rebase"
        },
    }
}

fn snapshot(
    target: &Target,
    pull: &Value,
    runs: &[Value],
    statuses: &[Value],
    reviews: &[Value],
) -> Snapshot {
    let mut checks = Vec::new();
    let mut failed = Vec::new();
    for run in runs {
        let state = match (run["status"].as_str(), run["conclusion"].as_str()) {
            (Some("completed"), Some("success" | "neutral" | "skipped")) => CheckState::Passed,
            (Some("completed"), _) => CheckState::Failed,
            _ => CheckState::Waiting,
        };
        let name = text(&run["name"]);
        // What was cancelled, or waits for a person, is nothing that a change could fix.
        let can_fix = ["failure", "timed_out"].map(Some);
        if state == CheckState::Failed && can_fix.contains(&run["conclusion"].as_str()) {
            let is_action = run["app"]["slug"] == "github-actions";
            let parts = ["title", "summary"].map(|part| text(&run["output"][part]));
            failed.push(FailedCheck {
                name: name.clone(),
                job: run["id"].as_u64().filter(|_| is_action),
                summary: parts.join("\n").trim().into(),
            });
        }
        checks.push(Check {
            name,
            state,
            url: web_address(&run["html_url"]),
        });
    }
    for status in statuses {
        let name = text(&status["context"]);
        let state = match status["state"].as_str() {
            Some("success") => CheckState::Passed,
            Some("pending") => CheckState::Waiting,
            _ => CheckState::Failed,
        };
        if state == CheckState::Failed {
            failed.push(FailedCheck {
                name: name.clone(),
                job: None,
                summary: text(&status["description"]),
            });
        }
        checks.push(Check {
            name,
            state,
            url: web_address(&status["target_url"]),
        });
    }
    let state = state(pull, &checks, reviews);
    Snapshot {
        pull: PullRequest {
            number: pull["number"].as_u64().unwrap_or_default(),
            title: text(&pull["title"]),
            url: web_address(&pull["html_url"]).unwrap_or_default(),
            base: text(&pull["base"]["ref"]),
            state,
            checks,
        },
        target: target.name.clone(),
        method: target.method,
        branch: text(&pull["head"]["ref"]),
        head: text(&pull["head"]["sha"]),
        failed,
    }
}

fn web_address(value: &Value) -> Option<String> {
    let url = value.as_str()?;
    url.starts_with("https://").then(|| url.to_owned())
}

fn state(pull: &Value, checks: &[Check], reviews: &[Value]) -> PullState {
    if pull["merged"] == true || pull["merged_at"].is_string() {
        return PullState::Merged;
    }
    if pull["state"] == "closed" {
        return PullState::Closed;
    }
    let any = |state| checks.iter().any(|check| check.state == state);
    let known = pull["mergeable_state"].as_str().unwrap_or("unknown");
    if pull["draft"] == true {
        PullState::Draft
    } else if known == "dirty" || pull["mergeable"] == false {
        PullState::Conflicts
    } else if any(CheckState::Failed) {
        PullState::Failing
    } else if any(CheckState::Waiting) {
        PullState::Checking
    } else if wants_changes(reviews) {
        PullState::ChangesRequested
    } else {
        match known {
            "clean" | "has_hooks" => PullState::Ready,
            "behind" => PullState::Behind,
            "unknown" => PullState::Unknown,
            _ => PullState::Blocked,
        }
    }
}

/// Whether the last word of somebody with access is that something has to change.
fn wants_changes(reviews: &[Value]) -> bool {
    let mut last: Vec<(&str, &str)> = Vec::new();
    for review in reviews.iter().filter(|review| has_access(review)) {
        let author = review["user"]["login"].as_str().unwrap_or_default();
        let state = review["state"].as_str().unwrap_or_default();
        if ["APPROVED", "CHANGES_REQUESTED", "DISMISSED"].contains(&state) {
            last.retain(|(known, _)| *known != author);
            last.push((author, state));
        }
    }
    last.iter().any(|(_, state)| *state == "CHANGES_REQUESTED")
}

fn has_access(comment: &Value) -> bool {
    let of = comment["author_association"].as_str().unwrap_or_default();
    ["OWNER", "MEMBER", "COLLABORATOR"].contains(&of)
}

fn comment(kind: &str, value: &Value, head: &str) -> Option<Comment> {
    let written = text(&value["body"]);
    let is_draft = value["state"] == "PENDING";
    if written.trim().is_empty() || is_draft || !has_access(value) {
        return None;
    }
    let commit = match kind {
        "line" => &value["original_commit_id"],
        _ => &value["commit_id"],
    };
    let line = value["line"].as_u64().or(value["original_line"].as_u64());
    let place = value["path"].as_str().map(|path| match line {
        Some(line) => format!("{path}:{line}"),
        None => path.to_owned(),
    });
    Some(Comment {
        id: format!("{kind} {}", value["id"]),
        author: text(&value["user"]["login"]),
        place,
        text: written.trim().into(),
        is_current: commit == head,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn here() -> Target {
        target(&json!({ "full_name": "ann/map", "allow_merge_commit": false }))
    }

    fn open(state: &str) -> Value {
        json!({
            "number": 7, "title": "Fix it", "state": "open", "draft": false, "mergeable": true,
            "mergeable_state": state, "html_url": "https://github.com/ann/map/pull/7",
            "base": { "ref": "main" }, "head": { "sha": "abc" },
        })
    }

    fn run(id: u64, status: &str, conclusion: Value) -> Value {
        json!({
            "id": id, "name": format!("job {id}"), "status": status, "conclusion": conclusion,
            "app": { "slug": "github-actions" }, "output": { "title": null, "summary": null },
        })
    }

    fn state_with(state: &str, runs: &[Value], reviews: &[Value]) -> PullState {
        snapshot(&here(), &open(state), runs, &[], reviews)
            .pull
            .state
    }

    #[test]
    fn it_is_only_ready_if_nothing_is_open() {
        let good = run(1, "completed", json!("success"));
        let skipped = run(2, "completed", json!("skipped"));
        let bad = run(3, "completed", json!("failure"));
        let cancelled = run(4, "completed", json!("cancelled"));
        let new = run(5, "queued", json!(null));
        let all = [good.clone(), skipped];
        assert_eq!(state_with("clean", &all, &[]), PullState::Ready);
        assert_eq!(state_with("blocked", &all, &[]), PullState::Blocked);
        assert_eq!(state_with("unstable", &all, &[]), PullState::Blocked);
        assert_eq!(state_with("something", &all, &[]), PullState::Blocked);
        assert_eq!(state_with("unknown", &all, &[]), PullState::Unknown);
        assert_eq!(state_with("behind", &all, &[]), PullState::Behind);
        assert_eq!(state_with("dirty", &all, &[]), PullState::Conflicts);
        assert_eq!(
            state_with("clean", &[bad, new.clone()], &[]),
            PullState::Failing
        );
        assert_eq!(state_with("clean", &[cancelled], &[]), PullState::Failing);
        assert_eq!(state_with("clean", &[good, new], &[]), PullState::Checking);
    }

    #[test]
    fn the_last_review_of_each_person_counts() {
        let review = |login: &str, state: &str, of: &str| json!({ "user": { "login": login }, "state": state, "author_association": of });
        let asked = review("ben", "CHANGES_REQUESTED", "MEMBER");
        let approved = review("ben", "APPROVED", "MEMBER");
        let stranger = review("eve", "CHANGES_REQUESTED", "NONE");
        let later = review("ben", "COMMENTED", "MEMBER");
        let of = |reviews: &[Value]| state_with("clean", &[], reviews);
        assert_eq!(of(&[asked.clone(), later]), PullState::ChangesRequested);
        assert_eq!(of(&[asked, approved]), PullState::Ready);
        assert_eq!(of(&[stranger]), PullState::Ready);
    }

    #[test]
    fn only_failures_that_a_change_can_fix_are_kept() {
        let runs = [
            run(1, "completed", json!("failure")),
            run(2, "completed", json!("cancelled")),
        ];
        let status = json!({ "context": "deploy", "state": "error", "description": "No space" });
        let found = snapshot(&here(), &open("clean"), &runs, &[status], &[]);
        let failed: Vec<_> = found.failed.iter().map(|f| (&*f.name, f.job)).collect();
        assert_eq!(failed, [("job 1", Some(1)), ("deploy", None)]);
        assert_eq!(found.method, "squash");
    }

    #[test]
    fn comments_of_strangers_are_left_out() {
        let comment_of = |of: &str| {
            json!({
                "id": 3, "body": "Rename this", "user": { "login": "ben" }, "path": "a.rs",
                "line": null, "original_line": 9, "original_commit_id": "abc", "commit_id": "def",
                "author_association": of,
            })
        };
        for of in ["NONE", "CONTRIBUTOR", "FIRST_TIME_CONTRIBUTOR"] {
            assert_eq!(comment("line", &comment_of(of), "abc"), None);
        }
        let kept = comment("line", &comment_of("OWNER"), "abc").unwrap();
        assert_eq!(kept.place.as_deref(), Some("a.rs:9"));
        assert!(kept.is_current);
    }

    #[test]
    fn branch_names_fit_into_a_query() {
        assert_eq!(encode("ann:fix/a&b"), "ann%3Afix%2Fa%26b");
    }
}

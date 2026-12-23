//! The pull request of a session, for both the terminal and the background process.

use std::{path::Path, sync::Arc};

use pony_engine::{Thread, ThreadLink};
use pony_protocol::{
    EventEnvelope, Mode,
    daemon::{CheckState, PullRequest, PullState, PullStatus},
};
use pony_pulls::{News, Pulls, Session};
use tokio::sync::mpsc::UnboundedReceiver;

struct Chat(ThreadLink);

impl Session for Chat {
    fn is_idle(&self) -> bool {
        self.0.is_idle()
    }

    fn can_edit(&self) -> bool {
        self.0.mode() != Some(Mode::Plan)
    }

    fn events(&self) -> Option<UnboundedReceiver<EventEnvelope>> {
        self.0.events()
    }

    fn send(&self, message: String) {
        self.0.send_message(message);
    }
}

/// Follows the pull request of the branch in `folder`, where the thread works.
pub fn of(
    thread: &Thread,
    folder: &Path,
    tell: impl Fn(Option<News>) + Send + Sync + 'static,
) -> Pulls {
    Pulls::new(folder, Arc::new(Chat(thread.link())), tell)
}

fn count(pull: &PullRequest, state: CheckState) -> usize {
    pull.checks.iter().filter(|c| c.state == state).count()
}

fn state(pull: &PullRequest) -> String {
    let failed = count(pull, CheckState::Failed);
    match pull.state {
        PullState::Merged => "merged".into(),
        PullState::Closed => "closed".into(),
        PullState::Draft => "a draft".into(),
        PullState::Conflicts => format!("conflicts with {}", pull.base),
        PullState::Failing => match failed {
            1 => "1 check failed".into(),
            failed => format!("{failed} checks failed"),
        },
        PullState::Checking => {
            let done = pull.checks.len() - count(pull, CheckState::Waiting);
            format!("{done} of {} checks done", pull.checks.len())
        }
        PullState::ChangesRequested => "a review asks for changes".into(),
        PullState::Behind => format!("needs the latest {}", pull.base),
        PullState::Blocked => "waits for a review or another rule of the repository".into(),
        PullState::Ready => "ready to merge".into(),
        PullState::Unknown => "GitHub still looks whether it can be merged".into(),
    }
}

/// A few words for the line at the bottom of the terminal.
pub fn short(status: &PullStatus) -> Option<String> {
    let pull = status.pull.as_ref()?;
    let more = match (status.fix, status.merge) {
        (true, true) => ", fixes and merges",
        (true, false) => ", fixes",
        (false, true) => ", merges when ready",
        (false, false) => "",
    };
    let state = match pull.state {
        PullState::Blocked => "blocked".into(),
        PullState::Unknown => "looking".into(),
        _ => state(pull),
    };
    Some(format!("#{}: {state}{more}", pull.number))
}

/// What `/pr` shows.
pub fn describe(status: Option<&PullStatus>) -> String {
    let Some(status) = status else {
        return "This project has no branch of a repository on GitHub.".into();
    };
    let mut lines = Vec::new();
    match &status.pull {
        Some(pull) => {
            lines.push(format!("#{} {}", pull.number, pull.title));
            lines.push(format!("{}, into {}", state(pull), pull.base));
            for check in &pull.checks {
                let mark = match check.state {
                    CheckState::Waiting => "…",
                    CheckState::Passed => "✓",
                    CheckState::Failed => "✗",
                };
                lines.push(format!("  {mark} {}", check.name));
            }
            lines.push(pull.url.clone());
        }
        None if status.problem.is_some() => {}
        None if status.on_main => lines.push(
            "The main branch is checked out. /pr open creates a branch and a pull request.".into(),
        ),
        None => lines.push("This branch has no pull request. /pr open creates one.".into()),
    }
    let is_open = status
        .pull
        .as_ref()
        .is_some_and(|pull| !matches!(pull.state, PullState::Merged | PullState::Closed));
    if is_open {
        lines.push(String::new());
        lines.push(match status.fix {
            true => "Pony fixes failed checks, review comments and conflicts. /pr fix off".into(),
            false => "/pr fix lets Pony fix failed checks, review comments and conflicts".into(),
        });
        lines.push(match status.merge {
            true => "Pony merges it once it is ready. /pr merge off".into(),
            false => "/pr merge lets Pony merge it once it is ready".into(),
        });
    }
    lines.extend(status.note.clone());
    lines.extend(status.problem.clone());
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use pony_protocol::daemon::Check;

    #[test]
    fn the_state_is_told_in_words() {
        let check = |name: &str, state| Check {
            name: name.into(),
            state,
            url: None,
        };
        let mut status = PullStatus {
            pull: Some(PullRequest {
                number: 7,
                title: "Fix the sum".into(),
                url: "https://github.com/ann/map/pull/7".into(),
                base: "main".into(),
                state: PullState::Checking,
                checks: vec![
                    check("test", CheckState::Passed),
                    check("lint", CheckState::Waiting),
                ],
            }),
            fix: true,
            ..PullStatus::default()
        };
        assert_eq!(short(&status).unwrap(), "#7: 1 of 2 checks done, fixes");
        let text = describe(Some(&status));
        assert!(text.contains("  ✓ test\n  … lint\n"), "{text}");
        assert!(text.contains("/pr fix off") && text.contains("/pr merge lets"));
        status.pull = None;
        assert_eq!(short(&status), None);
        assert!(describe(Some(&status)).contains("/pr open"));
    }
}

//! Follows the pull request that belongs to the branch of a session.
//!
//! [`Pulls`] shows how it stands. If the user wants it, it also lets the agent fix failed checks,
//! review comments and conflicts, and merges once everything is ready. Everything here goes through
//! the user's own `git` and `gh`. The agent only changes files, and never needs access to GitHub.

mod follow;
mod github;
mod local;
mod log;

pub use follow::{News, Pulls, Session};

/// Runs a program and returns what it wrote. The errors are messages for the user.
async fn run(
    mut command: tokio::process::Command,
    name: &str,
    limit: std::time::Duration,
) -> Result<std::process::Output, String> {
    command
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        // Otherwise Windows opens a console window for each program.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match tokio::time::timeout(limit, command.output()).await {
        Err(_) => Err(format!("{name} did not answer in time.")),
        Ok(Err(error)) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(format!("{name} is not installed."))
        }
        Ok(Err(error)) => Err(format!("Cannot start {name}: {error}")),
        Ok(Ok(output)) => Ok(output),
    }
}

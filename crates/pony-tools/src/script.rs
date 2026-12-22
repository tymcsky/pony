//! Commands that the user set up, such as hooks. They get input and run outside the sandbox.

use std::{io, time::Duration};

use tokio_util::sync::CancellationToken;

use crate::{
    ToolContext,
    process::{self, End},
    shell::without_colors,
};

const MAX_KEPT_BYTES: usize = 1024 * 1024;

pub struct Finished {
    /// `None` if the command was stopped.
    pub code: Option<i32>,
    pub output: String,
    pub errors: String,
}

/// Runs a command in the project folder and gives it `input`.
pub async fn run_script(
    context: &ToolContext,
    script: &str,
    input: String,
    timeout: Duration,
    cancel: &CancellationToken,
) -> io::Result<Finished> {
    let mut command = context.shell.command(script, &context.root, None);
    for name in &context.hidden_env {
        command.env_remove(name);
    }
    let (mut output, mut errors) = (Vec::new(), Vec::new());
    let add = |chunk: &[u8], is_error: bool| {
        let kept = if is_error { &mut errors } else { &mut output };
        if kept.len() + chunk.len() <= MAX_KEPT_BYTES {
            kept.extend_from_slice(chunk);
        }
    };
    let end = process::run_with_input(command, Some(input.into()), timeout, cancel, add).await?;
    let text = |bytes: &[u8]| without_colors(&String::from_utf8_lossy(bytes).replace("\r\n", "\n"));
    Ok(Finished {
        code: match end {
            End::Exited(status) => status.code(),
            End::TimedOut | End::Cancelled => None,
        },
        output: text(&output),
        errors: text(&errors),
    })
}

//! Commands that Pony runs beside the work of the model, such as a compiler. They have the same limits as a
//! command of the model.

use std::time::Duration;

use tokio_util::sync::CancellationToken;

use crate::{
    ToolContext,
    process::{self, End},
    shell::{self, without_colors},
};

const MAX_KEPT_BYTES: usize = 1024 * 1024;

/// Runs a command in the project folder and returns the beginning of what it wrote. `None` if it was stopped, or
/// did not end in time. Dropping the future stops the command too.
pub async fn run_aside(
    context: &ToolContext,
    script: &str,
    input: Option<String>,
    timeout: Duration,
    cancel: CancellationToken,
) -> Result<impl Future<Output = Option<String>> + Send + 'static, String> {
    let input = input.map(String::into_bytes);
    let (command, guard) = shell::command(context, script, false).await?;
    Ok(async move {
        // The sandbox has to be there for as long as the command.
        let _guard = guard;
        let mut output = Vec::new();
        let add = |chunk: &[u8], _| {
            if output.len() + chunk.len() <= MAX_KEPT_BYTES {
                output.extend_from_slice(chunk);
            }
        };
        // Nobody asked for this command, so one that cannot start is the same as one that finds nothing.
        let end = process::run_with_input(command, input, timeout, &cancel, add)
            .await
            .ok()?;
        matches!(end, End::Exited(_)).then(|| {
            let text = String::from_utf8_lossy(&output).replace("\r\n", "\n");
            without_colors(&text)
        })
    })
}

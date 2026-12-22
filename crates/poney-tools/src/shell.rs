use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

use async_trait::async_trait;
use poney_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse,
    process::{self, End},
};

const DEFAULT_TIMEOUT: u64 = 120;
const MAX_TIMEOUT: u64 = 1800;
const MAX_OUTPUT_BYTES: usize = 30_000;
/// Output beyond this is not even kept in memory.
const MAX_KEPT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Posix,
    PowerShell,
}

/// The program that runs commands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shell {
    pub program: PathBuf,
    pub kind: ShellKind,
}

impl Shell {
    /// Picks PowerShell on Windows, and bash or sh elsewhere.
    pub fn detect() -> Self {
        if cfg!(windows) {
            let program = find("pwsh.exe").or_else(|| find("powershell.exe"));
            Self::new(program.unwrap_or_else(|| "powershell.exe".into()))
        } else {
            Self::new(find("bash").unwrap_or_else(|| "/bin/sh".into()))
        }
    }

    pub fn new(program: PathBuf) -> Self {
        let name = program.file_stem().unwrap_or_default().to_string_lossy();
        let kind = match name.to_lowercase().as_str() {
            "pwsh" | "powershell" => ShellKind::PowerShell,
            _ => ShellKind::Posix,
        };
        Shell { program, kind }
    }

    pub fn name(&self) -> String {
        let name = self.program.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    fn command(&self, script: &str) -> Command {
        let mut command = Command::new(&self.program);
        match self.kind {
            ShellKind::Posix => {
                command.arg("-c").arg(script);
                // Bash would run the file that this names before the command.
                command.env_remove("BASH_ENV").env_remove("ENV");
            }
            ShellKind::PowerShell => {
                command.args(["-NoLogo", "-NoProfile", "-NonInteractive"]);
                command.args(["-OutputFormat", "Text", "-Command"]);
                // Write UTF-8, and report whether the last command failed, as Bash does.
                command.arg(format!(
                    "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n\
                     $ProgressPreference = 'SilentlyContinue'\n\
                     {script}\n\
                     if ($?) {{ exit 0 }}\n\
                     if ($LASTEXITCODE) {{ exit $LASTEXITCODE }}\n\
                     exit 1"
                ));
            }
        }
        // Colours would only cost the model tokens.
        command.env("NO_COLOR", "1");
        command
    }
}

/// Removes the terminal's colour codes, which some programs write even when asked not to.
fn without_colors(text: &str) -> String {
    let mut parts = text.split("\u{1b}[");
    let mut plain = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        let code = part.find(|c: char| !c.is_ascii_digit() && c != ';');
        match code {
            Some(end) if part[end..].starts_with('m') => plain.push_str(&part[end + 1..]),
            _ => {
                plain.push_str("\u{1b}[");
                plain.push_str(part);
            }
        }
    }
    plain
}

fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(program))
        .find(|file| file.is_file())
}

pub struct RunCommand {
    description: String,
}

impl RunCommand {
    pub fn new(shell: &Shell) -> Self {
        let syntax = match shell.kind {
            ShellKind::Posix => "",
            // The version that comes with Windows is older.
            ShellKind::PowerShell if shell.name().eq_ignore_ascii_case("powershell") => {
                " Write PowerShell 5.1, not Bash: && and || do not exist, so use ; and if ($?)."
            }
            ShellKind::PowerShell => " Write PowerShell 7, not Bash.",
        };
        RunCommand {
            description: format!(
                "Runs a command with {} in the project folder and returns its output.{syntax} Each \
                 call starts a new shell, so a changed folder or variable does not carry over. \
                 There is no input, so commands must not ask questions or open an editor. \
                 Processes that are still running when the command ends are stopped.",
                shell.name()
            ),
        }
    }
}

#[derive(Deserialize)]
struct Input {
    command: String,
    #[serde(default)]
    timeout_seconds: Option<u64>,
}

struct Run {
    command: String,
    timeout: Duration,
}

impl Tool for RunCommand {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "shell".into(),
            description: self.description.clone(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "timeout_seconds": {
                        "type": "integer", "minimum": 1, "maximum": MAX_TIMEOUT,
                        "description": format!("Default: {DEFAULT_TIMEOUT}"),
                    },
                },
                "required": ["command"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        if input.command.trim().is_empty() || input.command.contains('\0') {
            return Err("The command is empty or contains a null character.".into());
        }
        let mut lines = input.command.trim().lines();
        let mut title = lines.next().unwrap_or_default().to_owned();
        if lines.next().is_some() {
            title.push_str(" …");
        }
        let seconds = input.timeout_seconds.unwrap_or(DEFAULT_TIMEOUT);
        Ok(Prepared {
            access: Access::Shell(input.command.clone()),
            title,
            diff: None,
            action: Box::new(Run {
                command: input.command,
                timeout: Duration::from_secs(seconds.clamp(1, MAX_TIMEOUT)),
            }),
        })
    }
}

#[async_trait]
impl Action for Run {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        let mut command = context.shell.command(&self.command);
        command.current_dir(&context.root);
        for name in &context.hidden_env {
            command.env_remove(name);
        }
        // Keep programs from waiting for a person.
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true");
        command
            .env("PAGER", "cat")
            .env("GIT_PAGER", "cat")
            .env("NO_COLOR", "1");

        let started = Instant::now();
        let mut kept = Vec::new();
        let mut dropped = 0;
        let end = process::run(command, self.timeout, &running.cancel, |chunk| {
            if kept.len() + chunk.len() <= MAX_KEPT_BYTES {
                kept.extend_from_slice(chunk);
                let _ = running
                    .output
                    .send(String::from_utf8_lossy(chunk).into_owned());
            } else {
                dropped += chunk.len();
            }
        })
        .await;
        let end = match end {
            Ok(end) => end,
            Err(error) => return ToolOutput::error(format!("Cannot run the command: {error}")),
        };
        let mut text = clip(
            &without_colors(&String::from_utf8_lossy(&kept)),
            MAX_OUTPUT_BYTES,
        );
        if dropped > 0 {
            text.push_str(&format!("\n[{dropped} more bytes were dropped]"));
        }
        let note = match end {
            End::Exited(status) if status.success() => {
                if text.trim().is_empty() {
                    text = "The command succeeded without output.".into();
                }
                return ToolOutput::ok(text);
            }
            End::Exited(status) => match status.code() {
                Some(code) => format!("[exit code {code}]"),
                None => format!("[{status}]"),
            },
            End::TimedOut => format!("[stopped after {} seconds]", self.timeout.as_secs()),
            End::Cancelled => format!(
                "[stopped by the user after {:.1} seconds]",
                started.elapsed().as_secs_f32()
            ),
        };
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        ToolOutput::error(text + &note)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;
    use tokio_util::sync::CancellationToken;

    async fn run(command: &str) -> ToolOutput {
        let project = Project::new(&[("here.txt", "")]);
        let tool = RunCommand::new(&project.context.shell);
        project
            .call(&tool, json!({"command": command, "timeout_seconds": 20}))
            .await
    }

    // These commands mean the same in Bash and in PowerShell.
    #[tokio::test]
    async fn output_and_exit_code_are_reported() {
        assert_eq!(run("echo hello").await.text.trim_end(), "hello");
        assert!(run("ls").await.text.contains("here.txt"));
        let failed = run("exit 3").await;
        assert!(failed.is_error);
        assert!(failed.text.ends_with("[exit code 3]"));
    }

    #[test]
    fn colors_are_removed() {
        assert_eq!(without_colors("\u{1b}[31;1mred\u{1b}[0m"), "red");
        assert_eq!(without_colors("a\u{1b}[2Jb\u{1b}["), "a\u{1b}[2Jb\u{1b}[");
    }

    #[tokio::test]
    async fn long_output_is_shortened() {
        let command = match Shell::detect().kind {
            ShellKind::Posix => "seq 1 20000",
            ShellKind::PowerShell => "1..20000",
        };
        let text = run(command).await.text;
        assert!(text.starts_with('1') && text.trim_end().ends_with("20000"));
        assert!(text.contains("bytes left out") && text.len() < MAX_OUTPUT_BYTES + 100);
    }

    #[tokio::test]
    async fn cancelling_stops_the_command() {
        let project = Project::new(&[]);
        let tool = RunCommand::new(&project.context.shell);
        let prepared = tool
            .prepare(json!({"command": "sleep 30"}), &project.context)
            .unwrap();
        let cancel = CancellationToken::new();
        let (output, _receiver) = tokio::sync::mpsc::unbounded_channel();
        let running = Running {
            cancel: cancel.clone(),
            output,
        };
        let started = Instant::now();
        let stop = async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            cancel.cancel();
        };
        let (result, ()) = tokio::join!(prepared.run(&project.context, running), stop);
        assert!(result.text.contains("stopped by the user"));
        assert!(started.elapsed() < Duration::from_secs(10));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn background_processes_are_stopped_and_do_not_block() {
        let started = Instant::now();
        let output = run("sleep 30 & echo $!").await;
        assert!(started.elapsed() < Duration::from_secs(5));
        let pid: i32 = output.text.trim().parse().unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The process is gone, or waits as a zombie for its new parent.
        let state = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        assert!(state.is_empty() || state.contains(") Z "), "{state}");
    }
}

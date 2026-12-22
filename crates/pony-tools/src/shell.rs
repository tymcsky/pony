use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use pony_sandbox::Sandbox;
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

    /// A command that runs the script in `root`.
    pub fn command(&self, script: &str, root: &Path, sandbox: Option<&Sandbox>) -> Command {
        let args = self.args(script);
        let mut command = match sandbox {
            Some(sandbox) => Command::from(sandbox.command(&self.program, &args)),
            None => {
                let mut command = Command::new(&self.program);
                command.args(args).current_dir(root);
                command
            }
        };
        // Bash would run the file that this names before the command.
        command.env_remove("BASH_ENV").env_remove("ENV");
        // Colours would only cost the model tokens.
        command.env("NO_COLOR", "1");
        command
    }

    fn args(&self, script: &str) -> Vec<OsString> {
        match self.kind {
            ShellKind::Posix => vec!["-c".into(), script.into()],
            ShellKind::PowerShell => {
                let options = ["-NoLogo", "-NoProfile", "-NonInteractive"];
                let mut args = options.map(OsString::from).to_vec();
                args.extend(["-OutputFormat", "Text", "-Command"].map(OsString::from));
                // Write UTF-8, and report whether the last command failed, as Bash does. `exit` would
                // throw away a table that is not printed yet, so the code is only set. Windows
                // PowerShell counts messages of a program as an error if they are redirected, even
                // if the program succeeded.
                args.push(
                    format!(
                        "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n\
                     $ProgressPreference = 'SilentlyContinue'\n\
                     {script}\n\
                     if ($?) {{ $PonyExit = 0 }}\n\
                     elseif ($LASTEXITCODE) {{ $PonyExit = $LASTEXITCODE }}\n\
                     elseif ($LASTEXITCODE -eq 0 -and $Error.Count -and \
                     $Error[0].FullyQualifiedErrorId -like 'NativeCommandError*') {{ $PonyExit = 0 }}\n\
                     else {{ $PonyExit = 1 }}\n\
                     $Host.SetShouldExit($PonyExit)"
                    )
                    .into(),
                );
                args
            }
        }
    }
}

/// Whether the output looks as if the sandbox was in the way.
fn looks_blocked(output: &str) -> bool {
    let output = output.to_lowercase();
    [
        "permission denied",
        "operation not permitted",
        "read-only file system",
        "access is denied",
        "access to the path",
        "unauthorizedaccess",
        "could not resolve",
        "couldn't resolve",
        "name resolution",
        "network is unreachable",
        "eai_again",
        "enotfound",
        // The Windows firewall, and Pony's own proxy.
        "forbidden by its access permissions",
        "os error 10013",
        "connect tunnel failed",
        "pony's sandbox does not allow",
    ]
    .iter()
    .any(|sign| output.contains(sign))
}

/// Removes the terminal's colour codes, which some programs write even when asked not to.
pub fn without_colors(text: &str) -> String {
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
    sandboxed: bool,
}

impl RunCommand {
    pub fn new(shell: &Shell, sandbox: Option<&Sandbox>) -> Self {
        let syntax = match shell.kind {
            ShellKind::Posix => "",
            // The version that comes with Windows is older.
            ShellKind::PowerShell if shell.name().eq_ignore_ascii_case("powershell") => {
                " Write PowerShell 5.1, not Bash: && and || do not exist, so use ; and if ($?)."
            }
            ShellKind::PowerShell => " Write PowerShell 7, not Bash.",
        };
        let limits = sandbox.map_or(String::new(), |sandbox| {
            let network = match (sandbox.blocks_network(), sandbox.hosts()) {
                (false, _) => String::new(),
                (true, []) => " It has no network.".into(),
                (true, hosts) => format!(
                    " It can only reach these hosts, through the proxy in HTTPS_PROXY: {}. Git, \
                     Node.js and Python can use it, but Cargo, curl and Invoke-WebRequest cannot.",
                    hosts.join(", ")
                ),
            };
            let reading = match sandbox.limits_reading() {
                true => {
                    " In the user's home folder it can read only the project and installed tools."
                }
                false => "",
            };
            format!(
                " It runs in a sandbox: it can write only to the project folder and the temporary \
                 folder.{network}{reading} If a command needs more, such as installing packages, \
                 set outside_sandbox, and the person is asked."
            )
        });
        RunCommand {
            sandboxed: sandbox.is_some(),
            description: format!(
                "Runs a command with {} in the project folder and returns its output.{syntax} Each \
                 call starts a new shell, so a changed folder or variable does not carry over. \
                 There is no input, so commands must not ask questions or open an editor. \
                 Processes that are still running when the command ends are stopped. For \
                 something that keeps running, such as a server, set background.{limits}",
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
    #[serde(default)]
    outside_sandbox: bool,
    #[serde(default)]
    background: bool,
}

struct Run {
    command: String,
    outside: bool,
    /// The title, if the command runs in the background.
    background: Option<String>,
    timeout: Duration,
}

impl Tool for RunCommand {
    fn spec(&self) -> ToolSpec {
        let mut spec = ToolSpec {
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
                    "background": {
                        "type": "boolean",
                        "description": "Return at once and let the command go on, without a time \
                                        limit. Read its output with background_output.",
                    },
                },
                "required": ["command"],
                "additionalProperties": false,
            }),
        };
        if self.sandboxed {
            spec.input_schema["properties"]["outside_sandbox"] = json!({
                "type": "boolean",
                "description": "Run without the sandbox. Only for commands that cannot work in it.",
            });
        }
        spec
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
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
        // Without a sandbox there is no difference.
        let outside = input.outside_sandbox && context.sandbox.is_some();
        if outside {
            title.push_str(" (outside the sandbox)");
        }
        let background = input.background.then(|| title.clone());
        if input.background {
            title.push_str(" (in the background)");
        }
        Ok(Prepared {
            access: match outside {
                true => Access::Unsandboxed(input.command.clone()),
                false => Access::Shell(input.command.clone()),
            },
            title,
            diff: None,
            action: Box::new(Run {
                command: input.command,
                outside,
                background,
                timeout: Duration::from_secs(seconds.clamp(1, MAX_TIMEOUT)),
            }),
        })
    }
}

#[async_trait]
impl Action for Run {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        let sandbox = context.sandbox.clone().filter(|_| !self.outside);
        let guard = match &sandbox {
            None => None,
            Some(sandbox) => {
                let sandbox = sandbox.clone();
                // This can take a while, and must not be cut off by the time limit.
                let ready = tokio::task::spawn_blocking(move || sandbox.prepare()).await;
                match ready.unwrap_or_else(|error| Err(std::io::Error::other(error))) {
                    Ok(guard) => Some(guard),
                    Err(error) => {
                        return ToolOutput::error(format!(
                            "The command did not run, because the sandbox cannot be set up: {error}"
                        ));
                    }
                }
            }
        };
        let shell = &context.shell;
        let mut command = shell.command(&self.command, &context.root, sandbox.as_deref());
        for name in &context.hidden_env {
            command.env_remove(name);
        }
        // Keep programs from waiting for a person.
        command
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_EDITOR", "true");
        command.env("PAGER", "cat").env("GIT_PAGER", "cat");

        if let Some(title) = self.background {
            return match context.background.start(command, title, guard) {
                Ok(id) => ToolOutput::ok(format!(
                    "Started as background command {id}. You are told when it ends."
                )),
                Err(message) => ToolOutput::error(message),
            };
        }
        let _guard = guard;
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
            context.result_limit(MAX_OUTPUT_BYTES),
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
        let hint = match sandbox.is_some() && looks_blocked(&text) {
            true => {
                "\n[The sandbox may have caused this. If the command needs more than the sandbox \
                 allows, run it again with outside_sandbox.]"
            }
            false => "",
        };
        ToolOutput::error(text + &note + hint)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;
    use tokio_util::sync::CancellationToken;

    // PowerShell can take many seconds to start on a busy machine.
    async fn run(command: &str) -> ToolOutput {
        let project = Project::new(&[("here.txt", "")]);
        let tool = RunCommand::new(&project.context.shell, None);
        project
            .call(&tool, json!({"command": command, "timeout_seconds": 120}))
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
        let ends = text.starts_with('1') && text.trim_end().ends_with("20000");
        assert!(ends, "{}", &text[text.len().saturating_sub(200)..]);
        assert!(text.contains("bytes left out") && text.len() < MAX_OUTPUT_BYTES + 100);
    }

    #[tokio::test]
    async fn cancelling_stops_the_command() {
        let project = Project::new(&[]);
        let tool = RunCommand::new(&project.context.shell, None);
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

    #[cfg(windows)]
    #[tokio::test]
    async fn both_powershells_print_tables_and_report_failures() {
        let project = Project::new(&[("here.txt", "")]);
        for program in ["powershell.exe", "pwsh.exe"] {
            let Some(program) = find(program) else {
                continue;
            };
            let tool = RunCommand::new(&Shell::new(program.clone()), None);
            let context = ToolContext::new(
                project.context.root.clone(),
                Shell::new(program.clone()),
                Vec::new(),
            );
            for (command, expected, is_error) in [
                ("Get-ChildItem | Select-Object Name", "here.txt", false),
                (
                    "Get-ChildItem | Measure-Object | Select-Object Count",
                    "1",
                    false,
                ),
                ("cmd /c 'echo built 1>&2' 2>&1", "built", false),
                ("cmd /c 'exit 7'", "[exit code 7]", true),
                ("Get-Item nope", "[exit code 1]", true),
                ("exit 3", "[exit code 3]", true),
            ] {
                let prepared = tool.prepare(json!({"command": command}), &context).unwrap();
                let (output, _receiver) = tokio::sync::mpsc::unbounded_channel();
                let cancel = CancellationToken::new();
                let result = prepared.run(&context, Running { cancel, output }).await;
                let shown = (program.display(), command, &result.text);
                assert!(result.text.contains(expected), "{shown:?}");
                assert_eq!(result.is_error, is_error, "{shown:?}");
            }
        }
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

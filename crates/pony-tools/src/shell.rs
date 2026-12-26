use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use pony_sandbox::{Guard, Sandbox};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip_and_keep,
    downloads::Downloads,
    foreground::{self, Waited},
    hang::{self, Watch},
    imports, missing, named_lines, outcome, parse, pipes,
    process::End,
    requote, retyped, runner_lines, screen, sign_in,
};

/// In the result of a command that is not done yet.
pub const GOES_ON: &str = "goes on as background command";

const DEFAULT_TIMEOUT: u64 = 120;
const MAX_TIMEOUT: u64 = 1800;
const MAX_OUTPUT_BYTES: usize = 30_000;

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

    /// The folder that `~` stands for in a command. `None` if that is not certain.
    pub fn user_folder(&self) -> Option<String> {
        match self.kind {
            ShellKind::PowerShell if cfg!(windows) => {
                let folder = env::var("USERPROFILE").ok()?;
                // PowerShell 5.1 makes `~` of these two, and a company can set them to a network drive.
                let parts = env::var("HOMEDRIVE").ok().zip(env::var("HOMEPATH").ok());
                let is_other = parts.is_some_and(|(drive, path)| {
                    !format!("{drive}{path}").eq_ignore_ascii_case(&folder)
                });
                (!is_other).then_some(folder)
            }
            ShellKind::Posix if !cfg!(windows) => env::var("HOME").ok(),
            _ => None,
        }
    }

    /// Whether this is the PowerShell that comes with Windows.
    pub(crate) fn is_old_powershell(&self) -> bool {
        self.kind == ShellKind::PowerShell && self.name().eq_ignore_ascii_case("powershell")
    }

    /// A command that runs the script in `root`.
    pub fn command(&self, script: &str, root: &Path, sandbox: Option<&Sandbox>) -> Command {
        self.start(self.args(script, false), root, sandbox)
    }

    /// Like [`Shell::command`], for the model: PowerShell also prints notes about what it hides.
    fn command_with_notes(&self, script: &str, root: &Path, sandbox: Option<&Sandbox>) -> Command {
        self.start(self.args(script, true), root, sandbox)
    }

    fn start(&self, args: Vec<OsString>, root: &Path, sandbox: Option<&Sandbox>) -> Command {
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

    fn args(&self, script: &str, notes: bool) -> Vec<OsString> {
        match self.kind {
            ShellKind::Posix => vec!["-c".into(), script.into()],
            ShellKind::PowerShell => {
                // Windows allows no scripts at first, and `npm` is one there. The commands of the
                // model could start any program anyway.
                let options = [
                    "-NoLogo",
                    "-NoProfile",
                    "-NonInteractive",
                    "-ExecutionPolicy",
                    "Bypass",
                ];
                let mut args = options.map(OsString::from).to_vec();
                let is_old = self.is_old_powershell();
                let encoding = if is_old { OLD_ENCODING } else { "" };
                let translated = is_old.then(|| and_then(script)).flatten();
                let script = translated.as_deref().unwrap_or(script);
                let script = match is_old {
                    true => without_mark(script),
                    false => script.into(),
                };
                args.extend(["-OutputFormat", "Text", "-Command"].map(OsString::from));
                // Write UTF-8, and report whether the last command failed, as Bash does. `exit` would
                // throw away a table that is not printed yet, so the code is only set.
                let after = outcome::after_powershell(notes);
                args.push(
                    format!(
                        "[Console]::OutputEncoding = [Text.Encoding]::UTF8\n\
                         $ProgressPreference = 'SilentlyContinue'\n\
                         {encoding}{script}\n{after}"
                    )
                    .into(),
                );
                args
            }
        }
    }
}

/// Windows PowerShell reads and writes files in the encoding of the system's language, which breaks
/// every letter beyond ASCII when it changes a file. Its own UTF-8 puts a mark in front that many
/// programs do not expect. So this replaces what .NET and PowerShell take for the encoding of the
/// system. PowerShell keeps a copy from when it started.
const OLD_ENCODING: &str = "\
try { $PonyUtf8 = New-Object Text.UTF8Encoding $false; \
foreach ($PonyType in [Text.Encoding], [psobject].Assembly.GetType('System.Management.Automation.ClrFacade')) { \
foreach ($PonyField in $PonyType.GetFields('NonPublic, Static')) { \
if ($PonyField.Name -like '*defaultEncoding') { $PonyField.SetValue($null, $PonyUtf8) } } }; \
$PSDefaultParameterValues['Out-File:Encoding'] = 'Default' } catch { $Error.Clear() }\n";

/// Asks for the encoding that [`OLD_ENCODING`] sets instead of `-Encoding utf8`, which puts a mark in
/// front of the file.
fn without_mark(script: &str) -> String {
    const OPTION: &str = "-encoding";
    let lower = script.to_ascii_lowercase();
    let (mut output, mut done) = (String::new(), 0);
    for (start, _) in lower.match_indices(OPTION) {
        let rest = &lower[start + OPTION.len()..];
        let value = rest.trim_start_matches([' ', ':']);
        let end = value.find(|c: char| !c.is_ascii_alphanumeric() && c != '-');
        if value.len() < rest.len() && matches!(&value[..end.unwrap_or(value.len())], "utf8") {
            let value = lower.len() - value.len();
            output.push_str(&script[done..value]);
            output.push_str("Default");
            done = value + "utf8".len();
        }
    }
    output + &script[done..]
}

/// Writes `a && b` so that Windows PowerShell understands it. `None` if there is nothing to do, or if
/// the script is not plain enough to be sure.
fn and_then(script: &str) -> Option<String> {
    if !script.contains("&&") {
        return None;
    }
    // The statements, each with its parts.
    let mut statements = vec![vec![String::new()]];
    let mut depth = 0_usize;
    let mut chars = script.trim().chars().peekable();
    while let Some(c) = chars.next() {
        let part = statements.last_mut()?.last_mut()?;
        match c {
            '`' => {
                part.push(c);
                part.extend(chars.next());
            }
            '\'' | '"' => {
                // A text over several lines has other rules.
                if part.ends_with('@') {
                    return None;
                }
                part.push(c);
                loop {
                    let next = chars.next()?;
                    part.push(next);
                    match next {
                        '`' if c == '"' => part.extend(chars.next()),
                        '$' if c == '"' && chars.peek() == Some(&'(') => return None,
                        _ if next == c => break,
                        _ => {}
                    }
                }
            }
            // PowerShell takes these for quotes too, and `#` starts a comment.
            '‘' | '’' | '‚' | '‛' | '“' | '”' | '„' | '#' => return None,
            '(' | '{' | '[' => {
                depth += 1;
                part.push(c);
            }
            ')' | '}' | ']' => {
                depth = depth.checked_sub(1)?;
                part.push(c);
            }
            '|' if chars.peek() == Some(&'|') => return None,
            '&' if chars.peek() == Some(&'&') => {
                if depth > 0 {
                    return None;
                }
                chars.next();
                statements.last_mut()?.push(String::new());
            }
            // A line that ends with a pipe or `&&` goes on in the next one.
            '\n' if part.trim().is_empty() || part.trim_end().ends_with('|') => part.push(c),
            ';' | '\n' if depth == 0 => statements.push(vec![String::new()]),
            _ => part.push(c),
        }
    }
    if depth > 0 {
        return None;
    }
    statements.retain(|parts| parts.len() > 1 || !parts[0].trim().is_empty());
    let mut lines = Vec::new();
    for parts in statements {
        if parts.iter().any(|part| part.trim().is_empty()) {
            return None;
        }
        let mut line = "$PonyStopped = $false; ".to_owned();
        for part in &parts[..parts.len() - 1] {
            line.push_str(&format!("{}; if ($?) {{ ", part.trim()));
        }
        line.push_str(parts.last()?.trim());
        line.push_str(&" } else { $PonyStopped = $true }".repeat(parts.len() - 1));
        lines.push(line);
    }
    Some(lines.join("\n"))
}

/// What to tell the model about why a command failed, if its output shows that.
pub(crate) fn failure_hint(context: &ToolContext, outside: bool, output: &str) -> Option<String> {
    // The sandbox looks like the cause of a wrong name too.
    missing::hint(context, output)
        .or_else(|| imports::hint(&context.root, output))
        .or_else(|| sign_in::hint(context, outside, output))
        .or_else(|| pipes::hint(context, outside, output))
        .or_else(|| sandbox_hint(context, outside, output))
}

/// What to tell the model if the output of a command looks as if the sandbox was in the way.
fn sandbox_hint(context: &ToolContext, outside: bool, output: &str) -> Option<String> {
    let sandbox = context.sandbox.as_ref().filter(|_| !outside)?;
    if sandbox.breaks_system_tls() && is_tls_failure(output) {
        return Some(
            "[The sandbox probably caused this, and not the internet or the address: programs that \
             use Windows' own TLS, such as curl.exe and Invoke-WebRequest, cannot open https \
             addresses in it. Run the same command again with outside_sandbox.]"
                .into(),
        );
    }
    let temp = temp_variable(context.shell.kind);
    match sandbox.closed_path(output) {
        Some(path) => Some(format!(
            "[The sandbox probably caused this: commands in it cannot use {path}, even if it \
             exists. Put what they need in the project or in {temp}, which is the same folder \
             inside and outside the sandbox. Or run the command again with outside_sandbox.]"
        )),
        None => looks_blocked(output).then(|| {
            "[The sandbox may have caused this. If the command needs more than the sandbox \
             allows, run it again with outside_sandbox.]"
                .into()
        }),
    }
}

/// Names the folder for downloaded tools.
pub const TOOLS_VARIABLE: &str = "PONY_TOOLS";

/// How a command writes [`TOOLS_VARIABLE`].
pub fn tools_variable(kind: ShellKind) -> String {
    match kind {
        ShellKind::Posix => format!("${TOOLS_VARIABLE}"),
        ShellKind::PowerShell => format!("$env:{TOOLS_VARIABLE}"),
    }
}

pub(crate) fn temp_variable(kind: ShellKind) -> &'static str {
    match kind {
        ShellKind::Posix => "$TMPDIR",
        ShellKind::PowerShell => "$env:TEMP",
    }
}

/// Whether a program says that it could not open a secure connection with Windows' own TLS.
fn is_tls_failure(output: &str) -> bool {
    // Windows PowerShell breaks lines anywhere between two words.
    let words: Vec<_> = output.split_whitespace().collect();
    let output = words.join(" ").to_lowercase();
    [
        "sec_e_no_credentials",
        "0x8009030e",
        "the underlying connection was closed",
        "could not create ssl/tls secure channel",
        "the ssl connection could not be established",
    ]
    .iter()
    .any(|sign| output.contains(sign))
}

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
            ShellKind::PowerShell if shell.is_old_powershell() => {
                " Write PowerShell 5.1, not Bash: || does not exist. It breaks quotes in code that \
                 is passed to another program, as with node -e or python -c, so write code with \
                 quotes or several lines to a file and run that."
            }
            ShellKind::PowerShell => " Write PowerShell 7, not Bash.",
        };
        let last = match shell.kind {
            ShellKind::Posix => "tail",
            ShellKind::PowerShell => "Select-Object -Last",
        };
        let limits = sandbox.map_or(String::new(), |sandbox| {
            let network = match (sandbox.blocks_network(), sandbox.hosts()) {
                (false, _) if sandbox.breaks_system_tls() => {
                    " curl.exe, Invoke-WebRequest and other programs that use Windows' own TLS \
                     cannot open https addresses in it, so set outside_sandbox for a download. \
                     Git, Node.js and Python can."
                        .into()
                }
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
            let accounts = match sandbox.hides_accounts() {
                true => {
                    " It hides the accounts that the person is signed in to, so set outside_sandbox \
                     for gh and git push."
                }
                false => "",
            };
            let temp = temp_variable(shell.kind);
            let downloads = match sandbox.tools() {
                Some(_) => {
                    let tools = tools_variable(shell.kind);
                    format!(
                        " Download tools to the folder {tools}, and unpack them there. It is the \
                         same one inside and outside the sandbox, and stays for later sessions. \
                         {temp} is deleted when the session is closed."
                    )
                }
                None => format!(
                    " {temp} is the same folder there, so download tools to it to use them in the \
                     sandbox afterwards. It is deleted when the session is closed."
                ),
            };
            format!(
                " It runs in a sandbox: it can write only to the project folder and the temporary \
                 folder {temp}. Inside the project, .pony and .git/config stay read-only, so \
                 write logs and other files of your own to {temp}.{network}{reading}{accounts} If a command needs more, such as installing \
                 packages, set outside_sandbox, and the person is asked.{downloads}"
            )
        });
        RunCommand {
            sandboxed: sandbox.is_some(),
            description: format!(
                "Runs a command with {} in the project folder and returns its output. Not for \
                 changing files: edit_file does that safely.{syntax} Each call starts a new shell, so a changed folder or variable does not carry over. \
                 There is no input, so commands must not ask questions or open an editor. \
                 Processes that are still running when the command ends are stopped. For \
                 something that keeps running, such as a server, set background. Long output is \
                 shortened for you. Do not pipe a program into {last}, because then nothing it \
                 prints is seen until it ends, also when it hangs.{limits}",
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
    /// Whether Pony repaired its quotes.
    is_requoted: bool,
    outside: bool,
    /// What the user sees of it in the list of background commands.
    title: String,
    in_background: bool,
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
                        "description": format!(
                            "How long to wait. Default: {DEFAULT_TIMEOUT}. After that the command \
                             goes on in the background."
                        ),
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
        let mut input: Input = parse(input)?;
        let requoted = requote::requoted(&input.command, &context.shell);
        let is_requoted = requoted.is_some();
        input.command = requoted.unwrap_or(input.command);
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
        // Only there do commands in the sandbox get a screen of their own.
        if cfg!(windows)
            && context.sandbox.is_some()
            && !outside
            && let Some(problem) = screen::problem(&input.command, context)
        {
            return Err(problem);
        }
        if !outside && let Some(problem) = sign_in::problem(&input.command, context) {
            return Err(problem);
        }
        if outside {
            title.push_str(" (outside the sandbox)");
        }
        let listed = title.clone();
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
                is_requoted,
                outside,
                title: listed,
                in_background: input.background,
                timeout: Duration::from_secs(seconds.clamp(1, MAX_TIMEOUT)),
            }),
        })
    }
}

/// Gets a command ready to run, in the sandbox unless it goes `outside`. The guard has to live as
/// long as the command.
pub(crate) async fn command(
    context: &ToolContext,
    script: &str,
    outside: bool,
) -> Result<(Command, Option<Guard>), String> {
    let sandbox = context.sandbox.clone().filter(|_| !outside);
    let guard = match &sandbox {
        None => None,
        Some(sandbox) => {
            let sandbox = sandbox.clone();
            // This can take a while, and must not be cut off by the time limit.
            let ready = tokio::task::spawn_blocking(move || sandbox.prepare()).await;
            let ready = ready.unwrap_or_else(|error| Err(std::io::Error::other(error)));
            Some(ready.map_err(|error| {
                format!("The command did not run, because the sandbox cannot be set up: {error}")
            })?)
        }
    };
    let shell = &context.shell;
    let mut command = shell.command_with_notes(script, &context.root, sandbox.as_deref());
    if let Some(sandbox) = context.sandbox.as_ref().filter(|_| outside) {
        sandbox.share_temp(command.as_std_mut());
    }
    for name in &context.hidden_env {
        command.env_remove(name);
    }
    if let Some(folder) = &context.tools {
        command.env(TOOLS_VARIABLE, folder);
    }
    // Keep programs from waiting for a person.
    command
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_EDITOR", "true");
    command.env("PAGER", "cat").env("GIT_PAGER", "cat");
    Ok((command, guard))
}

/// Ends the last line, so that something else can follow.
pub(crate) fn end_line(text: &mut String) {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
}

#[async_trait]
impl Action for Run {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        let ready = command(context, &self.command, self.outside).await;
        let (command, guard) = match ready {
            Ok(ready) => ready,
            Err(message) => return ToolOutput::error(message),
        };

        let downloads = Downloads::of(&self.command, context);
        if self.in_background {
            let started = context
                .background
                .start(command, self.title, guard, downloads);
            return match started {
                Ok(id) => {
                    let how = sign_in::after_start(&self.command, context)
                        .unwrap_or_else(|| context.background.how_to_wait().into());
                    ToolOutput::ok(format!("Started as background command {id}. {how}"))
                }
                Err(message) => ToolOutput::error(message),
            };
        }
        let known = context.unchanged_files();
        let watch = Watch::of(&self.command, &context.root, command.as_std());
        let started = Instant::now();
        let cancel = context.background.cancel_token();
        let waited = foreground::wait(command, self.timeout, watch, &cancel, &running).await;
        let (waited, printed) = match waited {
            Ok(waited) => waited,
            Err(error) => return ToolOutput::error(format!("Cannot run the command: {error}")),
        };
        let mut text = without_colors(&String::from_utf8_lossy(&printed.kept));
        if matches!(&waited, Waited::Ended(End::Exited(status)) if !status.success()) {
            text = runner_lines::left_out(&text);
        }
        let mut text = clip_and_keep(context, &text, context.result_limit(MAX_OUTPUT_BYTES));
        if printed.dropped > 0 {
            text.push_str(&format!("\n[{} more bytes were dropped]", printed.dropped));
        }
        let changes = context.report_changes(&known).unwrap_or_default()
            + &retyped::hint(context, &self.command).unwrap_or_default()
            + if self.is_requoted { requote::NOTE } else { "" };
        let hint = |text: &str| {
            let hint = failure_hint(context, self.outside, text);
            hint.map_or(String::new(), |hint| format!("\n{hint}"))
        };
        let note = match waited {
            Waited::StillRuns(live) => {
                let jobs = &context.background;
                let moved = jobs.adopt(live, self.title, printed.kept, cancel, (guard, downloads));
                let seconds = self.timeout.as_secs();
                if let Ok(id) = moved {
                    end_line(&mut text);
                    return ToolOutput::ok(format!(
                        "{text}[It still runs after {seconds} seconds, so it {GOES_ON} {id}. {} \
                         If it hangs or is no longer needed, use \
                         stop_background.{}]{changes}",
                        jobs.how_to_wait(),
                        hang::hint(&self.command)
                    ));
                }
                format!("[stopped after {seconds} seconds]")
            }
            Waited::Failed(error) => format!(
                "[stopped after {:.0} seconds, because the script failed and Godot then went on without \
                 printing anything: {error}\nWhat comes after Godot in the command did not run. Fix the \
                 error. A test ends at once if it prints what is wrong and calls quit(1), instead of \
                 using assert. If it was still at work, run it with background.]",
                started.elapsed().as_secs_f32()
            ),
            Waited::Ended(End::Exited(status)) => {
                let shell = context.shell.kind;
                let outcome = outcome::describe(&self.command, shell, status, &text);
                let outcome = match downloads {
                    Some(downloads) => {
                        let check = downloads.check(outcome, self.outside, context, &running);
                        check.await
                    }
                    None => outcome,
                };
                // PowerShell was told to ignore an error, but it may be why there is no result.
                if !outcome.is_error {
                    let hint = match outcome::only_ignored_errors(&text) {
                        true => hint(&text),
                        // A script goes on after `gh` has failed.
                        false if sign_in::uses_account(&self.command) => hint(&text),
                        false => String::new(),
                    };
                    return ToolOutput::ok(outcome.text + &hint + &changes);
                }
                text = outcome.text;
                String::new()
            }
            Waited::Ended(End::TimedOut | End::Cancelled) => format!(
                "[stopped by the user after {:.1} seconds]",
                started.elapsed().as_secs_f32()
            ),
        };
        if !note.is_empty() {
            end_line(&mut text);
        }
        let hint = hint(&text);
        let lines = named_lines::shown(context, &text).unwrap_or_default();
        if !lines.is_empty() {
            *context.failure.lock().unwrap() = Some(text.clone() + &lines);
        }
        ToolOutput::error(text + &note + &lines + &hint + &changes)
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
    fn a_failure_of_the_systems_tls_is_known() {
        // As curl.exe and Windows PowerShell write it.
        for output in [
            "curl: (35) schannel: AcquireCredentialsHandle failed: SEC_E_NO_CREDENTIALS (0x8009030e)",
            "\"The underlying connection was closed: An unexpected error \r\noccurred on a receive.\"",
            "The underlying connection \r\nwas closed: An unexpected error occurred on a send.",
        ] {
            assert!(is_tls_failure(output), "{output}");
        }
        assert!(!is_tls_failure(
            "curl: (22) The requested URL returned error: 404"
        ));
    }

    #[tokio::test]
    async fn an_error_page_is_no_success() {
        let save = "echo https://example.org/a.zip; 'Not Found' | Set-Content a.zip";
        let command = match Shell::detect().kind {
            ShellKind::Posix => save.replace("'Not Found' | Set-Content", "echo Not Found >"),
            ShellKind::PowerShell => save.into(),
        };
        let output = run(&command).await;
        assert!(output.is_error);
        assert!(
            output.text.contains("[But the download failed"),
            "{}",
            output.text
        );
    }

    #[tokio::test]
    async fn changes_to_known_files_are_shown() {
        let project = Project::new(&[("a.txt", "one\ntwo\n"), ("b.txt", "b\n")]);
        let tool = RunCommand::new(&project.context.shell, None);
        let read = &crate::read::ReadFile;
        for name in ["a.txt", "b.txt"] {
            project.call(read, json!({"path": name})).await;
        }
        let run = json!({"command": "echo three >> a.txt; rm b.txt; echo new > c.txt"});
        let output = project.call(&tool, run).await;
        assert!(output.text.contains("The command changed a.txt."));
        assert!(output.text.contains("two") && output.text.contains("three"));
        assert!(!output.text.contains("b.txt") && !output.text.contains("c.txt"));
        // The model has seen the change, so it can go on from there.
        let write = json!({"path": "a.txt", "content": "all new\n"});
        let output = project.call(&crate::edit::WriteFile, write).await;
        assert!(!output.is_error, "{}", output.text);
        let run = json!({"command": "echo hello"});
        assert_eq!(project.call(&tool, run).await.text.trim_end(), "hello");
    }

    #[test]
    fn colors_are_removed() {
        assert_eq!(without_colors("\u{1b}[31;1mred\u{1b}[0m"), "red");
        assert_eq!(without_colors("a\u{1b}[2Jb\u{1b}["), "a\u{1b}[2Jb\u{1b}[");
    }

    #[test]
    fn chains_are_written_for_the_old_powershell() {
        let end = "} else { $PonyStopped = $true }";
        assert_eq!(
            and_then("node --check 'a && b' && node a.js\nls").unwrap(),
            format!(
                "$PonyStopped = $false; node --check 'a && b'; if ($?) {{ node a.js {end}\n\
                 $PonyStopped = $false; ls"
            )
        );
        assert_eq!(
            and_then("a &&\n b | % { $_; 1 } && c").unwrap(),
            format!(
                "$PonyStopped = $false; a; if ($?) {{ b | % {{ $_; 1 }}; if ($?) {{ c {end} {end}"
            )
        );
        for script in [
            "a; b",
            "a && b || c",
            "(a && b)",
            "a && \"$(b)\"",
            "@'\nx\n'@ && b",
            "a # && b",
            "a && ",
            "a && 'b",
        ] {
            assert_eq!(and_then(script), None, "{script}");
        }
    }

    #[tokio::test]
    async fn a_failed_godot_test_does_not_use_up_its_time() {
        let started = Instant::now();
        let output = run("echo 'SCRIPT ERROR: Assertion failed.'; sleep 100 # godot -s t.gd").await;
        assert!(output.is_error, "{}", output.text);
        assert!(output.text.contains("the script failed"), "{}", output.text);
        assert!(started.elapsed() < Duration::from_secs(90));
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
        assert!(text.contains("bytes left out") && text.len() < MAX_OUTPUT_BYTES + 300);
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
        let mut wrong = Vec::new();
        for program in ["powershell.exe", "pwsh.exe"] {
            let Some(program) = find(program) else {
                continue;
            };
            let project = Project::new(&[("here.txt", "")]);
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
                ("echo one && echo two", "two", false),
                ("cmd /c 'exit 4' && echo two", "[exit code 4]", true),
                ("cmd /c 'exit 4' && echo two; echo three", "three", false),
                ("Set-Content s.ps1 'echo ran'; ./s.ps1", "ran", false),
                // Letters beyond ASCII must survive, and no mark may come in front of them.
                (
                    "(Get-Content u.txt -Raw) -replace 'a', 'b' | Set-Content u.txt -NoNewline; \
                     Get-Content u.txt; 'é' > v.txt; [IO.File]::ReadAllBytes(\"$PWD/u.txt\")[0]; \
                     [IO.File]::ReadAllBytes(\"$PWD/v.txt\")[0]",
                    "bθ—",
                    false,
                ),
                (
                    "Set-Content m.txt 'mark' -Encoding utf8; \
                     \"first $([IO.File]::ReadAllBytes(\"$PWD/m.txt\")[0])\"",
                    "first 109",
                    false,
                ),
            ] {
                if command.contains("u.txt") {
                    std::fs::write(context.root.join("u.txt"), "aθ—").unwrap();
                }
                let prepared = tool.prepare(json!({"command": command}), &context).unwrap();
                let (output, _receiver) = tokio::sync::mpsc::unbounded_channel();
                let cancel = CancellationToken::new();
                let result = prepared.run(&context, Running { cancel, output }).await;
                let numbers: Vec<_> = result.text.split_whitespace().skip(1).collect();
                let is_right = result.text.contains(expected)
                    && result.is_error == is_error
                    && (expected != "bθ—" || numbers == ["98", "195"]);
                if !is_right {
                    wrong.push((program.clone(), command, result.text));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    /// Runs each command in every PowerShell that there is. A result has to contain the first text,
    /// not contain the second one, and be a failure or not.
    async fn check_powershells(cases: &[(&str, &str, &str, bool)]) {
        let mut wrong = Vec::new();
        for program in ["powershell.exe", "pwsh.exe", "pwsh"] {
            let Some(program) = find(program) else {
                continue;
            };
            let project = Project::new(&[("here.txt", "one\ntwo\n")]);
            let shell = Shell::new(program.clone());
            let tool = RunCommand::new(&shell, None);
            let context = ToolContext::new(project.context.root.clone(), shell, Vec::new());
            for (command, expected, unwanted, is_error) in cases {
                let prepared = tool.prepare(json!({"command": command}), &context).unwrap();
                let (output, _receiver) = tokio::sync::mpsc::unbounded_channel();
                let cancel = CancellationToken::new();
                let result = prepared.run(&context, Running { cancel, output }).await;
                let has_unwanted = !unwanted.is_empty() && result.text.contains(unwanted);
                if !result.text.contains(expected) || has_unwanted || result.is_error != *is_error {
                    wrong.push((program.clone(), *command, result.text));
                }
            }
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[tokio::test]
    async fn errors_that_powershell_ignores_are_no_failure_but_are_named() {
        check_powershells(&[
            (
                "Get-Command nope -ErrorAction SilentlyContinue | Select-Object Source",
                "[Ignored 1 error, as the command asked: ",
                "exit code",
                false,
            ),
            ("echo a; Get-Item nope -ea 0", "nope", "exit code", false),
            ("Get-Item nope 2>$null", "[Ignored 1 error", "", false),
            (
                "Get-Item nope -ErrorAction:Ignore",
                "exit code 0",
                "",
                false,
            ),
            (
                "$ErrorActionPreference = 'SilentlyContinue'\nGet-Item nope",
                "[Ignored 1 error",
                "",
                false,
            ),
            // Nothing depends on this error, and nobody needs to know.
            (
                "Remove-Item nope -ea 0; echo done",
                "done",
                "Ignored",
                false,
            ),
            (
                "Get-Item nope -ea 0; Get-Item no2",
                "exit code 1",
                "Ignored",
                true,
            ),
            (
                "Get-Item nope; Get-Item here.txt -ea 0",
                "here.txt",
                "exit code",
                false,
            ),
            (
                "Get-Item nope -ErrorAction Continue",
                "exit code 1",
                "Ignored",
                true,
            ),
            (
                "echo SilentlyContinue; Get-Item nope",
                "exit code 1",
                "Ignored",
                true,
            ),
            (
                "Get-Item nope -ea 0 && echo two",
                "exit code 1",
                "two\n",
                true,
            ),
        ])
        .await;
    }

    #[tokio::test]
    async fn searches_without_a_match_are_explained() {
        check_powershells(&[
            (
                "Get-Content here.txt | Select-String 'one|two' -SimpleMatch",
                "leave out -SimpleMatch",
                "",
                false,
            ),
            (
                "Get-Content here.txt | sls 'one|two' | % Line",
                "two",
                "[",
                false,
            ),
        ])
        .await;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn exit_codes_of_programs_are_explained() {
        let many = "cmd /c 'for /l %i in (1,1,30000) do @echo line %i' | Select-Object -First 2";
        check_powershells(&[
            (many, "line 2", "exit code", false),
            // The code of an older command does not count.
            (
                "cmd /c 'exit 7'; Get-Command nope -ea 0",
                "[Ignored",
                "exit code",
                false,
            ),
            ("cmd /c 'exit 7'; Get-Item nope", "[exit code 1]", "", true),
            (
                "cmd /c 'exit 7' | Select-String x",
                "[exit code 7]",
                "",
                true,
            ),
            ("cmd /c 'exit 7' 2>$null", "[exit code 7]", "", true),
            ("cmd /c 'exit 7'; echo a", "a", "exit code", false),
            (
                "where.exe nope-nope",
                "[exit code 1: nothing was found",
                "",
                false,
            ),
            (
                "findstr zzz here.txt",
                "[exit code 1: nothing was found",
                "",
                false,
            ),
            (
                "notepad.exe; echo a",
                "did not wait for notepad.exe",
                "",
                false,
            ),
            (
                "Set-Content f.ps1 'exit 5'; ./f.ps1",
                "[exit code 5]",
                "",
                true,
            ),
        ])
        .await;
    }

    #[test]
    fn utf8_is_written_without_a_mark() {
        for (script, expected) in [
            ("sc a.js x -Encoding utf8", "sc a.js x -Encoding Default"),
            (
                "gc a -encoding:UTF8 | Out-File é -Encoding  utf8 -Append",
                "gc a -encoding:Default | Out-File é -Encoding  Default -Append",
            ),
            ("sc a x -Encoding utf8BOM", "sc a x -Encoding utf8BOM"),
            ("sc a x -Encoding ascii", "sc a x -Encoding ascii"),
        ] {
            assert_eq!(without_mark(script), expected);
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

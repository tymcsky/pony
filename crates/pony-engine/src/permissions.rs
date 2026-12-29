//! The permission gate. Every tool call passes through it before it runs.
//!
//! Deny rules win over ask rules, which win over allow rules, which win over the defaults: reading
//! inside the project is allowed, and everything else asks. The mode changes these defaults: with
//! accepted edits, changes inside the project are allowed too, with commands that the sandbox keeps
//! inside it, and in plan mode nothing may change. Auto mode is like accepted edits, but it never asks
//! for permission: the model looks at what would ask, and what only the person may decide is refused.

mod guarded;
mod outside;
mod several;
#[cfg(test)]
mod shared_files_tests;

use std::{
    borrow::Cow,
    fs,
    path::{Path, PathBuf},
    str::FromStr,
    sync::{Arc, Mutex},
};

use globset::{GlobBuilder, GlobMatcher};
use pony_protocol::Mode;
use pony_tools::{Access, Keeps, ShellKind, paths};

use crate::{
    command,
    powershell::{self, Files, Read},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scope {
    Read,
    Edit,
    Shell,
    Unsandboxed,
    Fetch,
    Mcp,
    Memory,
}

/// A rule such as `read(docs/**)`, `edit(src/**)`, `shell(cargo test *)` or just `shell`.
#[derive(Clone, Debug)]
pub struct Rule {
    text: String,
    scope: Scope,
    pattern: Option<Pattern>,
}

#[derive(Clone, Debug)]
enum Pattern {
    Path(GlobMatcher),
    Command(String),
}

impl FromStr for Rule {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        let text = text.trim();
        let (name, pattern) = match text.split_once('(') {
            Some((name, rest)) => {
                let pattern = rest.strip_suffix(')').filter(|p| !p.trim().is_empty());
                let pattern = pattern.ok_or_else(|| format!("invalid rule `{text}`"))?;
                (name.trim(), Some(pattern.trim()))
            }
            None => (text, None),
        };
        let scope = match name {
            "read" => Scope::Read,
            "edit" => Scope::Edit,
            "shell" => Scope::Shell,
            "unsandboxed" => Scope::Unsandboxed,
            "fetch" => Scope::Fetch,
            "mcp" => Scope::Mcp,
            "memory" if pattern.is_none() => Scope::Memory,
            _ => {
                return Err(format!(
                    "invalid rule `{text}`: use read, edit, shell, unsandboxed, fetch, mcp or memory"
                ));
            }
        };
        let pattern = match (scope, pattern) {
            (_, None) => None,
            (Scope::Shell | Scope::Unsandboxed | Scope::Fetch | Scope::Mcp, Some(pattern)) => {
                Some(Pattern::Command(pattern.into()))
            }
            (_, Some(pattern)) => Some(Pattern::Path(path_glob(pattern)?)),
        };
        Ok(Rule {
            text: text.into(),
            scope,
            pattern,
        })
    }
}

fn path_glob(pattern: &str) -> Result<GlobMatcher, String> {
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let pattern = match pattern.contains('/') {
        true => pattern.to_owned(),
        false => format!("**/{pattern}"),
    };
    GlobBuilder::new(&pattern)
        .literal_separator(true)
        .case_insensitive(cfg!(any(windows, target_os = "macos")))
        .build()
        .map(|glob| glob.compile_matcher())
        .map_err(|error| format!("invalid pattern `{pattern}`: {error}"))
}

impl Rule {
    fn matches_path(&self, scope: Scope, path: &str) -> bool {
        self.scope == scope
            && match &self.pattern {
                None => true,
                Some(Pattern::Path(glob)) => glob.is_match(path),
                Some(Pattern::Command(_)) => false,
            }
    }

    fn matches_command(&self, scope: Scope, words: &[String]) -> bool {
        self.scope == scope
            && match &self.pattern {
                None => true,
                Some(Pattern::Command(pattern)) => matches_line(pattern, &words.join(" ")),
                Some(Pattern::Path(_)) => false,
            }
    }

    /// The same for a rule that forbids something or asks. Windows runs `Git.EXE` for `git`, so there
    /// capital letters make no difference.
    fn restricts_command(&self, scope: Scope, words: &[String], shell: ShellKind) -> bool {
        self.matches_command(scope, words)
            || shell == ShellKind::PowerShell
                && self.scope == scope
                && matches!(&self.pattern, Some(Pattern::Command(pattern))
                    if matches_line(&pattern.to_lowercase(), &words.join(" ").to_lowercase()))
    }
}

fn matches_line(pattern: &str, line: &str) -> bool {
    // `cargo test *` also means `cargo test` alone.
    let bare = pattern.strip_suffix(" *");
    bare.is_some_and(|start| wildcard(start, line)) || wildcard(pattern, line)
}

/// Matches text against a pattern in which `*` stands for any characters.
pub fn wildcard(pattern: &str, text: &str) -> bool {
    let Some((start, rest)) = pattern.split_once('*') else {
        return pattern == text;
    };
    let Some(mut text) = text.strip_prefix(start) else {
        return false;
    };
    let mut parts: Vec<_> = rest.split('*').collect();
    let end = parts.pop().unwrap_or("");
    for part in parts {
        match text.find(part) {
            Some(at) => text = &text[at + part.len()..],
            None => return false,
        }
    }
    text.ends_with(end)
}

#[derive(Clone, Debug, Default)]
pub struct Rules {
    pub allow: Vec<Rule>,
    pub ask: Vec<Rule>,
    pub deny: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Ask {
        reason: String,
        /// What an approval for the rest of the session would cover.
        session: Option<Grant>,
        /// Whether only the person can answer, also in auto mode.
        person: bool,
    },
    Deny {
        reason: String,
    },
}

/// A permission that lasts until the session is closed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Grant {
    ProjectEdits,
    ReadFile(PathBuf),
    Command(String),
    Unsandboxed(String),
    Fetch(String),
    /// A tool of an MCP server, as `server/tool`.
    Mcp(String),
    Memory,
    /// Agreeing to a plan with this switches to [`Mode::AcceptEdits`].
    AcceptEdits,
}

impl Grant {
    pub fn describe(&self, root: &Path) -> String {
        match self {
            Grant::ProjectEdits | Grant::AcceptEdits => "all edits inside the project".into(),
            Grant::ReadFile(path) => format!("reading {}", paths::display(root, path)),
            Grant::Fetch(site) => format!("everything from {site}"),
            Grant::Memory => "all changes to its notes".into(),
            Grant::Mcp(tool) => format!("every call of {tool}"),
            Grant::Command(_) | Grant::Unsandboxed(_) => "exactly this command".into(),
        }
    }
}

pub struct Gate {
    root: PathBuf,
    /// The folder with Pony's own settings.
    home: PathBuf,
    /// More folders that may be read, such as those of skills.
    readable: Vec<PathBuf>,
    shell: ShellKind,
    /// The project's folder for downloaded tools, which is in `home`.
    tools: Option<PathBuf>,
    /// The project's folder for what the agent saves for the person, which is in `home` too.
    artifacts: Option<PathBuf>,
    /// The temporary folder of the commands, which belongs to this session alone.
    temp: Option<PathBuf>,
    /// What `~` means in a command, if that is known.
    user_folder: Option<String>,
    rules: Rules,
    /// These two are shared with the gates of sub-agents.
    grants: Arc<Mutex<Vec<Grant>>>,
    mode: Arc<Mutex<Mode>>,
    /// Nothing may be changed, whatever the mode is.
    read_only: bool,
    /// The project folder is a copy, so changes to it do not have to ask.
    free: bool,
    /// How far the sandbox keeps commands in the project.
    keeps: Keeps,
    /// Commands run in a sandbox, in which `.pony` stays as it is.
    sandboxed: bool,
}

impl Gate {
    /// `root` and `home` must have their links resolved.
    pub fn new(root: PathBuf, home: PathBuf, shell: ShellKind, rules: Rules) -> Self {
        Gate {
            root,
            home,
            readable: Vec::new(),
            shell,
            tools: None,
            artifacts: None,
            temp: None,
            user_folder: None,
            rules,
            grants: Arc::default(),
            mode: Arc::default(),
            read_only: false,
            free: false,
            keeps: Keeps::Little,
            sandboxed: false,
        }
    }

    /// Says how far commands are kept in the project. Those that can do no more than change it are allowed
    /// where edits are.
    pub fn with_kept(mut self, keeps: Keeps) -> Self {
        self.keeps = keeps;
        self
    }

    /// Says whether commands run in a sandbox, whatever that allows.
    pub fn with_sandbox(mut self, sandboxed: bool) -> Self {
        self.sandboxed = sandboxed;
        self
    }

    /// The gate for a sub-agent. It never allows more than this one, and follows its mode.
    pub fn for_agent(&self, read_only: bool) -> Self {
        Gate {
            root: self.root.clone(),
            home: self.home.clone(),
            readable: self.readable.clone(),
            shell: self.shell,
            tools: self.tools.clone(),
            artifacts: self.artifacts.clone(),
            temp: self.temp.clone(),
            user_folder: self.user_folder.clone(),
            rules: self.rules.clone(),
            grants: self.grants.clone(),
            mode: self.mode.clone(),
            read_only: self.read_only || read_only,
            free: false,
            keeps: self.keeps,
            sandboxed: self.sandboxed,
        }
    }

    /// The same rules for a copy of the project. The project itself can be read. With `free`,
    /// changes to files in the copy do not ask.
    pub fn in_copy(mut self, copy: PathBuf, free: bool) -> Self {
        let project = std::mem::replace(&mut self.root, copy);
        self.readable.push(project);
        self.free = free;
        self
    }

    /// Whether these files may be changed. This asks about all of them at once.
    pub fn check_changes(&self, paths: &[PathBuf]) -> Verdict {
        let mut question: Option<(String, Option<Grant>)> = None;
        for path in paths {
            match self.check_write(path) {
                Verdict::Allow => {}
                deny @ Verdict::Deny { .. } => return deny,
                Verdict::Ask {
                    reason, session, ..
                } => match &question {
                    // An answer for the rest of the session has to cover all files.
                    Some((_, Some(_))) if session.is_none() => question = Some((reason, None)),
                    Some(_) => {}
                    None => question = Some((reason, session)),
                },
            }
        }
        match question {
            Some((reason, session)) => ask_person(reason, session),
            None => Verdict::Allow,
        }
    }

    /// Why nothing may be changed now. `None` if it may.
    fn frozen(&self) -> Option<&'static str> {
        match (self.read_only, self.mode()) {
            (true, _) => Some(READ_ONLY),
            (false, Mode::Plan) => Some(PLAN_MODE),
            _ => None,
        }
    }

    /// Allows reading these folders, which must have their links resolved.
    pub fn with_readable(mut self, folders: Vec<PathBuf>) -> Self {
        self.readable = folders;
        self
    }

    /// Says where the project's downloaded tools are. Commands that use them are like any others.
    pub fn with_tools(mut self, folder: Option<PathBuf>) -> Self {
        self.tools = folder;
        self
    }

    /// Says where the project's artifacts are. They can be changed like the files of the project.
    pub fn with_artifacts(mut self, folder: Option<PathBuf>) -> Self {
        self.artifacts = folder;
        self
    }

    /// Says where commands have their temporary files. Commands may write there anyway, so the agent may do the
    /// same with its other tools. The path must have its links resolved.
    pub fn with_temp(mut self, folder: Option<PathBuf>) -> Self {
        self.readable.extend(folder.clone());
        self.temp = folder;
        self
    }

    /// Says what `~` means in a command, so that it is clear which files such a command reads.
    pub fn with_user_folder(mut self, folder: Option<String>) -> Self {
        self.user_folder = folder;
        self
    }

    pub fn grant(&self, grant: Grant) {
        self.grants.lock().unwrap().push(grant);
    }

    /// Whether nothing may be changed, whatever the mode is.
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    pub fn mode(&self) -> Mode {
        *self.mode.lock().unwrap()
    }

    pub fn set_mode(&self, mode: Mode) {
        *self.mode.lock().unwrap() = mode;
    }

    fn has_grant(&self, grant: &Grant) -> bool {
        self.grants.lock().unwrap().contains(grant)
    }

    pub fn check(&self, access: &Access) -> Verdict {
        match access {
            Access::Read(path) => self.check_read(path),
            Access::Write(path) => self.check_write(path),
            Access::WriteAll(paths) => self.check_write_all(paths),
            Access::Shell(script) => self.check_shell(script),
            Access::Unsandboxed(script) => self.check_unsandboxed(script),
            Access::Fetch(site) => self.check_fetch(site),
            Access::Mcp { server, tool } => self.check_mcp(&format!("{server}/{tool}")),
            Access::Remember => self.check_memory(),
            Access::Nothing => Verdict::Allow,
            Access::Question { .. } => Verdict::Ask {
                reason: "Pony needs your answer to go on".into(),
                session: None,
                person: true,
            },
            Access::Plan(_) if self.mode() == Mode::Plan => {
                ask_person("Pony asks to carry out this plan", Some(Grant::AcceptEdits))
            }
            Access::Plan(_) => deny("There is no need to ask, because plan mode is not on."),
        }
    }

    /// Applies the deny and ask rules, which come before everything else.
    fn restrict(&self, matches: impl Fn(&Rule) -> bool) -> Option<Verdict> {
        if let Some(rule) = self.rules.deny.iter().find(|rule| matches(rule)) {
            return Some(Verdict::Deny {
                reason: format!("The rule `{}` denies this.", rule.text),
            });
        }
        let rule = self.rules.ask.iter().find(|rule| matches(rule))?;
        Some(ask_person(
            format!("The rule `{}` asks first", rule.text),
            None,
        ))
    }

    /// An address can carry data away, so each new site asks.
    fn check_fetch(&self, site: &str) -> Verdict {
        let words = [site.to_owned()];
        let matches = |rule: &Rule| rule.matches_command(Scope::Fetch, &words);
        if let Some(verdict) = self.restrict(matches) {
            return verdict;
        }
        let grant = Grant::Fetch(site.into());
        if self.rules.allow.iter().any(matches) || self.has_grant(&grant) {
            return Verdict::Allow;
        }
        ask(format!("It would load a page from {site}"), Some(grant))
    }

    /// Notes come back in every later session, so nothing gets there unnoticed.
    fn check_memory(&self) -> Verdict {
        let matches = |rule: &Rule| rule.scope == Scope::Memory;
        if let Some(verdict) = self.restrict(matches) {
            return verdict;
        }
        if self.rules.allow.iter().any(matches) || self.has_grant(&Grant::Memory) {
            return Verdict::Allow;
        }
        ask(
            "Pony would know this in later sessions too",
            Some(Grant::Memory),
        )
    }

    fn check_mcp(&self, tool: &str) -> Verdict {
        let words = [tool.to_owned()];
        let matches = |rule: &Rule| rule.matches_command(Scope::Mcp, &words);
        if let Some(verdict) = self.restrict(matches) {
            return verdict;
        }
        // Whether a tool changes something is not known, so the user decides about each call.
        if self.frozen().is_some() {
            return ask_person(
                "Nothing may be changed now, but this tool could change something",
                None,
            );
        }
        let grant = Grant::Mcp(tool.into());
        if self.rules.allow.iter().any(matches) || self.has_grant(&grant) {
            return Verdict::Allow;
        }
        ask(format!("It would call the MCP tool {tool}"), Some(grant))
    }

    fn check_read(&self, path: &Path) -> Verdict {
        let name = paths::display(&self.root, path);
        let matches = |rule: &Rule| rule.matches_path(Scope::Read, &name);
        if let Some(verdict) = self.restrict(matches) {
            return verdict;
        }
        let grant = Grant::ReadFile(path.into());
        // A rule for all files is not meant for secrets.
        let named = |rule: &&Rule| rule.pattern.is_some() && matches(rule);
        if self.rules.allow.iter().any(|rule| named(&rule)) || self.has_grant(&grant) {
            return Verdict::Allow;
        }
        if paths::is_sensitive(path) {
            return ask_person("The file may hold secrets", Some(grant));
        }
        let mut folders = self.readable.iter().chain([&self.root]);
        if folders.any(|folder| path.starts_with(folder)) || self.rules.allow.iter().any(matches) {
            return Verdict::Allow;
        }
        ask("The path is outside the project", Some(grant))
    }

    fn check_write(&self, path: &Path) -> Verdict {
        let name = paths::display(&self.root, path);
        let matches = |rule: &Rule| rule.matches_path(Scope::Edit, &name);
        let restricted = self.restrict(matches);
        if let Some(verdict @ Verdict::Deny { .. }) = restricted {
            return verdict;
        }
        if let Some(reason) = self.frozen() {
            return deny(reason);
        }
        // Changing these could widen the agent's own permissions, or run code later.
        let within = |folder: &Option<PathBuf>| {
            let rest = path.strip_prefix(folder.as_ref()?).ok()?;
            Some(rest.to_owned())
        };
        let in_tools = within(&self.tools);
        let in_artifacts = within(&self.artifacts);
        let in_temp = within(&self.temp);
        let own = in_tools.as_ref().or(in_artifacts.as_ref());
        let guarded = match own.or(in_temp.as_ref()) {
            Some(rest) => guarded::is_in_own_folder(rest),
            None => path.starts_with(&self.home) || guarded::is_in_own_folder(path),
        };
        if guarded {
            return ask_person("It would change Git's or Pony's own files", None);
        }
        if self.free && path.starts_with(&self.root) {
            return Verdict::Allow;
        }
        let is_own = in_artifacts.is_some() || in_temp.is_some();
        let inside = path.starts_with(&self.root) || is_own;
        if let Some(verdict) = restricted {
            return verdict;
        }
        let accepted = self.mode().accepts_edits() || self.has_grant(&Grant::ProjectEdits);
        if self.rules.allow.iter().any(matches) || (inside && accepted) {
            return Verdict::Allow;
        }
        match inside {
            true => ask("Changes to files ask first", Some(Grant::ProjectEdits)),
            false if in_tools.is_some() => ask("The file is among the project's tools", None),
            false => ask("The file is outside the project", None),
        }
    }

    /// The programs in a command, for finding the rules about them.
    fn programs(&self, script: &str, plain: Option<&Vec<Vec<String>>>) -> Vec<Vec<String>> {
        let mut commands = match plain {
            Some(commands) => commands.clone(),
            None => command::rough_split(script),
        };
        // Rules also match a program that is given with its folder or its ending, such as /bin/rm or
        // git.exe.
        let short: Vec<Vec<String>> = commands
            .iter()
            .map(|words| {
                let mut words = words.clone();
                if let Some(name) = words[0].rsplit(['/', '\\']).next() {
                    let ending = name.len().saturating_sub(4);
                    let is_program = name.get(ending..).is_some_and(|end| {
                        [".exe", ".cmd", ".bat"].contains(&&*end.to_lowercase())
                    });
                    words[0] = name[..if is_program { ending } else { name.len() }].into();
                }
                words
            })
            .collect();
        commands.extend(short);
        commands
    }

    /// Outside the sandbox, only rules made for that allow anything, apart from commands that do nothing but
    /// read what the agent may read anyway. Those are also allowed where there is no sandbox.
    fn check_unsandboxed(&self, script: &str) -> Verdict {
        let plain = command::split(script, self.shell);
        let programs = self.programs(script, plain.as_ref());
        let named = |rule: &Rule, words: &Vec<String>| {
            rule.restricts_command(Scope::Shell, words, self.shell)
                || rule.restricts_command(Scope::Unsandboxed, words, self.shell)
        };
        let matches = |rule: &Rule| programs.iter().any(|words| named(rule, words));
        if let Some(verdict) = self.restrict(matches) {
            return verdict;
        }
        if let Some(reason) = self.frozen() {
            return deny(reason);
        }
        // Git can start programs that the project names, such as a file monitor.
        let uses_git = programs
            .iter()
            .any(|words| words[0].to_lowercase().starts_with("git"));
        if !uses_git && self.only_reads_allowed_files(script) {
            return Verdict::Allow;
        }
        let grant = Grant::Unsandboxed(script.into());
        let allows = |words: &Vec<String>| {
            let mut rules = self.rules.allow.iter();
            rules.any(|rule| rule.matches_command(Scope::Unsandboxed, words))
        };
        let everything = |rule: &Rule| rule.scope == Scope::Unsandboxed && rule.pattern.is_none();
        if self.has_grant(&grant)
            || self.rules.allow.iter().any(everything)
            || plain.is_some_and(|commands| commands.iter().all(allows))
        {
            return Verdict::Allow;
        }
        let reason = "It would run outside the sandbox, with all your permissions";
        self.ask_about(script, reason.into(), grant)
    }

    fn check_shell(&self, script: &str) -> Verdict {
        let plain = command::split(script, self.shell);
        let programs = self.programs(script, plain.as_ref());
        let matches = |rule: &Rule| {
            let mut all = programs.iter();
            all.any(|words| rule.restricts_command(Scope::Shell, words, self.shell))
        };
        if let Some(verdict) = self.restrict(matches) {
            return verdict;
        }
        let frozen = self.frozen();
        let planning = frozen.is_some();
        let grant = Grant::Command(script.into());
        if !planning && (self.has_grant(&grant) || self.allows_everything_in_shell()) {
            return Verdict::Allow;
        }
        let powershell = self.shell == ShellKind::PowerShell;
        if self.only_reads_allowed_files(script) {
            return Verdict::Allow;
        }
        if !planning && self.is_kept(script) && !self.needs_a_look(script, &programs) {
            return Verdict::Allow;
        }
        if self.sandboxed && !planning && guarded::deletes_from_pony(script, &self.root, self.shell)
        {
            return deny(KEPT_BY_SANDBOX);
        }
        let Some(mut commands) = plain else {
            if let Some(reason) = frozen {
                return deny(reason);
            }
            let reason = "The command uses shell syntax that rules cannot check";
            return self.ask_about(script, reason.into(), grant);
        };
        // Commands start in the project folder, so going there changes nothing.
        let is_root = |path: &str| paths::resolve(&self.root, path).is_ok_and(|p| p == self.root);
        if commands.len() > 1
            && let [program, path] = &commands[0][..]
            && program == "cd"
            && is_root(path)
        {
            commands.remove(0);
        }
        // What a command reads is only known if it stays in the project folder. In PowerShell a pipe
        // can also pass on the names of files to read.
        let moves = |words: &Vec<String>| {
            let program = words[0].to_lowercase();
            [
                "cd",
                "chdir",
                "pushd",
                "popd",
                "sl",
                "set-location",
                "push-location",
                "pop-location",
            ]
            .contains(&program.as_str())
        };
        let clear = !commands.iter().any(moves) && !(powershell && script.contains('|'));
        let allowed = |words: &Vec<String>| {
            let rule = self
                .rules
                .allow
                .iter()
                .any(|rule| rule.matches_command(Scope::Shell, words));
            (rule && !planning) || (clear && self.only_reads(words))
        };
        match commands.iter().find(|words| !allowed(words)) {
            None => Verdict::Allow,
            Some(_) if planning => deny(frozen.unwrap_or(PLAN_MODE)),
            Some(words) => self.ask_about(script, format!("No rule allows `{}`", words[0]), grant),
        }
    }

    /// Whether a command can do no more than change the project, in a mode that allows this.
    fn is_kept(&self, script: &str) -> bool {
        match self.keeps {
            Keeps::Little => false,
            Keeps::Everything => self.mode().accepts_edits(),
            // In auto mode, a model would look at it instead of the person. A small one refuses many
            // harmless commands, and a look is not needed for one that can neither change nor send anything
            // else. Only what it reads could be private.
            Keeps::Changes => {
                self.mode() == Mode::Auto && !outside::names_other_files(script, &self.root)
            }
        }
    }

    /// Whether a command that can only change the project could still do something there that the
    /// user should see first: change Git's history or Pony's files, which `/undo` does not bring
    /// back, or print a secret. This finds what a command names, not what it hides on purpose.
    fn needs_a_look(&self, script: &str, programs: &[Vec<String>]) -> bool {
        let uses_git = programs.iter().any(|words| {
            let name = words[0].to_lowercase();
            matches!(&*name, "git" | "git.exe")
                && command::read_only_args(&self.without_root(words)).is_none()
        });
        uses_git || guarded::names_guarded_files(script, &self.root, &[])
    }

    /// Asks about a command. Only the person decides about one that names such files.
    fn ask_about(&self, script: &str, reason: String, grant: Grant) -> Verdict {
        let folders = [&self.tools, &self.artifacts].into_iter().flatten();
        let folders: Vec<&Path> = folders.map(PathBuf::as_path).collect();
        // The tools and the artifacts are next to each other, in what Pony keeps for the project.
        let own = folders.first().and_then(|folder| folder.parent());
        if !guarded::names_guarded_files(script, &self.root, &folders) {
            return ask(reason, Some(grant));
        }
        // Nobody is asked in auto mode, and the agent can put this right itself.
        if self.mode() == Mode::Auto
            && let Some(mistaken) = guarded::mistaken_folder(script, &self.root, &folders, own)
        {
            return deny(mistaken);
        }
        // In auto mode the agent reads the reason, and can leave out what it names.
        let reason = match self.mode() {
            Mode::Auto => NAMES_GUARDED.into(),
            _ => reason,
        };
        ask_person(reason, Some(grant))
    }

    fn allows_everything_in_shell(&self) -> bool {
        let bare = |rule: &Rule| rule.scope == Scope::Shell && rule.pattern.is_none();
        self.rules.allow.iter().any(bare)
    }

    /// Whether a script does nothing but read what the agent may read anyway.
    fn only_reads_allowed_files(&self, script: &str) -> bool {
        let user_folder = self.user_folder.as_deref();
        match self.shell {
            ShellKind::PowerShell => powershell::reads(script, user_folder)
                .is_some_and(|reads| self.allows_reads(&reads)),
            ShellKind::Posix => user_folder
                .and_then(|folder| command::split_in_home(script, folder))
                .is_some_and(|commands| commands.iter().all(|words| self.only_reads(words))),
        }
    }

    /// Whether the agent may read all this anyway.
    fn allows_reads(&self, reads: &[Read]) -> bool {
        let mut budget = MAX_LISTED;
        let may_read = |path: &Path| self.check_read(path) == Verdict::Allow;
        reads.iter().all(|read| match read {
            Read::Path(path) => paths::resolve(&self.root, path).is_ok_and(|path| may_read(&path)),
            Read::Names(path) => paths::resolve(&self.root, path).is_ok_and(|p| self.may_list(&p)),
            Read::GoTo(path) => paths::resolve(&self.root, path).is_ok_and(|p| p == self.root),
            Read::Git(words) => self.only_reads(words),
            Read::Contents(files) => {
                let base = paths::resolve(&self.root, &files.base);
                base.is_ok_and(|base| {
                    may_read(&base) && self.allows_contents(&base, files, &mut budget)
                })
            }
        })
    }

    /// Whether the names in a folder may be listed. In auto mode, this can be anywhere on this computer,
    /// except in Pony's own folder, and unless a rule is against it. What is in the files still counts
    /// as reading them.
    fn may_list(&self, folder: &Path) -> bool {
        match self.check_read(folder) {
            Verdict::Allow => true,
            Verdict::Ask { person, .. } => {
                !person && self.mode() == Mode::Auto && !folder.starts_with(&self.home)
            }
            Verdict::Deny { .. } => false,
        }
    }

    /// Whether a command does nothing but delete some of these files, which the agent made itself, and
    /// it may change them without asking.
    pub fn only_deletes(&self, script: &str, own: &[PathBuf]) -> bool {
        let Some(files) = command::deleted_files(script, self.shell) else {
            return false;
        };
        files.iter().all(|file| {
            paths::resolve(&self.root, file)
                .is_ok_and(|path| own.contains(&path) && self.check_write(&path) == Verdict::Allow)
        })
    }

    /// Looks for files that the agent may not read. A folder with too many files counts as one.
    fn allows_contents(&self, folder: &Path, files: &Files, budget: &mut usize) -> bool {
        let entries = match fs::read_dir(folder) {
            Ok(entries) => entries,
            // The command will not find it either, or it is a file.
            Err(_) => return !folder.is_dir(),
        };
        for entry in entries {
            let Some(rest) = budget.checked_sub(1) else {
                return false;
            };
            *budget = rest;
            let Ok(entry) = entry else {
                return false;
            };
            let Ok(kind) = entry.file_type() else {
                return false;
            };
            let path = entry.path();
            if kind.is_dir() {
                if files.deep && !self.allows_contents(&path, files, budget) {
                    return false;
                }
                continue;
            }
            // A link can lead to a folder with anything in it.
            let is_link = kind.is_symlink();
            if is_link && path.is_dir() {
                if files.deep {
                    return false;
                }
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            let counts = files.names.as_ref();
            if !counts.is_none_or(|names| names.iter().any(|pattern| wildcard(pattern, &name))) {
                continue;
            }
            let target = match is_link {
                true => paths::canonical(&path).unwrap_or(path),
                false => path,
            };
            if self.check_read(&target) != Verdict::Allow {
                return false;
            }
        }
        true
    }

    /// `git -C` with the project folder is the same as Git without it.
    fn without_root<'a>(&self, words: &'a [String]) -> Cow<'a, [String]> {
        match words {
            [git, option, path, rest @ ..]
                if git == "git"
                    && option == "-C"
                    && paths::resolve(&self.root, path).is_ok_and(|path| path == self.root) =>
            {
                [&words[..1], rest].concat().into()
            }
            _ => words.into(),
        }
    }

    /// Whether a command only prints things that the agent may read anyway.
    fn only_reads(&self, words: &[String]) -> bool {
        let words = &*self.without_root(words);
        let Some(args) = command::read_only_args(words) else {
            return false;
        };
        // PowerShell reads more than files this way, such as `env:NAME`.
        let git = words[0] == "git";
        if self.shell == ShellKind::PowerShell && !git && args.iter().any(|arg| arg.contains(':')) {
            return false;
        }
        args.iter()
            // `--file=x`, Git's `HEAD:x` and PowerShell's `x,y` hold paths too.
            .flat_map(|arg| {
                let whole = (!git || !arg.contains(':')).then_some(&**arg);
                arg.split(['=', ',', ':']).chain(whole)
            })
            .filter(|part| !part.is_empty())
            .all(|part| match paths::resolve(&self.root, part) {
                Ok(path) => self.check_read(&path) == Verdict::Allow,
                Err(_) => false,
            })
    }
}

/// How many files are looked at before a command that reads them all.
const MAX_LISTED: usize = 20_000;

const READ_ONLY: &str = "Your task is only to look, so you may not change anything, and only commands \
                         that just read are allowed, such as git status.";
const NAMES_GUARDED: &str = "It names files of Git or Pony, or one that may hold secrets";
const KEPT_BY_SANDBOX: &str = "The sandbox does not let commands change .pony, so this cannot work. If \
                               you made the file yourself and it has to go, set outside_sandbox, and \
                               the person is asked. Write the next one to the temporary folder.";
const PLAN_MODE: &str = "Plan mode is on, so nothing may be changed yet, and only commands that \
                         just read are allowed, such as git status. Finish the plan with other \
                         tools and show it with present_plan.";

fn deny(reason: impl Into<String>) -> Verdict {
    Verdict::Deny {
        reason: reason.into(),
    }
}

fn ask(reason: impl Into<String>, session: Option<Grant>) -> Verdict {
    Verdict::Ask {
        reason: reason.into(),
        session,
        person: false,
    }
}

/// The same for what only the person may decide. Auto mode refuses it.
fn ask_person(reason: impl Into<String>, session: Option<Grant>) -> Verdict {
    Verdict::Ask {
        reason: reason.into(),
        session,
        person: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        #[cfg_attr(windows, expect(dead_code, reason = "it keeps the folder"))]
        dir: tempfile::TempDir,
        gate: Gate,
    }

    fn fixture(allow: &[&str], ask: &[&str], deny: &[&str]) -> Fixture {
        let rules = |texts: &[&str]| texts.iter().map(|t| t.parse().unwrap()).collect();
        let dir = tempfile::tempdir().unwrap();
        let root = paths::canonical(dir.path()).unwrap();
        let rules = Rules {
            allow: rules(allow),
            ask: rules(ask),
            deny: rules(deny),
        };
        let gate = Gate::new(root, "/home/u/.pony".into(), ShellKind::Posix, rules);
        Fixture { dir, gate }
    }

    impl Fixture {
        fn check(&self, kind: &str, target: &str) -> &'static str {
            let path = || self.gate.root.join(target);
            let access = match kind {
                "read" => Access::Read(path()),
                "write" => Access::Write(path()),
                "outside" => Access::Unsandboxed(target.into()),
                "fetch" => Access::Fetch(target.into()),
                "mcp" => {
                    let (server, tool) = target.split_once('/').unwrap();
                    Access::Mcp {
                        server: server.into(),
                        tool: tool.into(),
                    }
                }
                "memory" => Access::Remember,
                "plan" => Access::Plan(target.into()),
                _ => Access::Shell(target.into()),
            };
            match self.gate.check(&access) {
                Verdict::Allow => "allow",
                Verdict::Ask { .. } => "ask",
                Verdict::Deny { .. } => "deny",
            }
        }
    }

    #[test]
    fn by_default_only_reading_the_project_is_allowed() {
        let f = fixture(&[], &[], &[]);
        assert_eq!(f.check("read", "src/a.rs"), "allow");
        assert_eq!(f.check("read", "/etc/passwd"), "ask");
        assert_eq!(f.check("read", ".env"), "ask");
        assert_eq!(f.check("write", "src/a.rs"), "ask");
        assert_eq!(f.check("shell", "cargo test"), "ask");
        assert_eq!(
            f.check("shell", "git status && ls -la src | head -n 5"),
            "allow"
        );
    }

    #[test]
    fn reading_commands_follow_the_rules_for_files() {
        let f = fixture(&[], &[], &["read(private/**)"]);
        for command in [
            "cat .env",
            "cat /etc/passwd",
            "cat ../other/x",
            "git show HEAD:.env",
            "git diff --output=x",
            "ls private/a",
            "cat private/a",
            "head --file=/etc/passwd",
            "cat a,.env",
            "cat a > b",
        ] {
            assert_eq!(f.check("shell", command), "ask", "{command}");
        }
        assert_eq!(f.check("read", "private/a"), "deny");
    }

    #[cfg(unix)]
    #[test]
    fn reading_commands_do_not_follow_links_out() {
        let f = fixture(&[], &[], &[]);
        std::os::unix::fs::symlink("/etc", f.dir.path().join("link")).unwrap();
        assert_eq!(f.check("shell", "cat link/passwd"), "ask");
    }

    #[test]
    fn rules_know_other_ways_to_write_a_program() {
        let mut f = fixture(&["shell"], &[], &["shell(git push *)"]);
        assert_eq!(f.check("shell", "git.exe push --force"), "deny");
        assert_eq!(f.check("shell", "GIT push --force"), "allow");
        f.gate.shell = ShellKind::PowerShell;
        for script in ["GIT push --force", "Git.EXE push", "cd src; git Push -f"] {
            assert_eq!(f.check("shell", script), "deny", "{script}");
        }
        assert_eq!(f.check("shell", "git pull"), "allow");
    }

    #[test]
    fn deny_wins_over_ask_and_ask_over_allow() {
        let f = fixture(
            &["edit(src/**)", "shell(git *)"],
            &["edit(src/gen/**)", "shell(git push *)"],
            &["edit(src/gen/keep.rs)", "shell(git push --force*)"],
        );
        assert_eq!(f.check("write", "src/a.rs"), "allow");
        assert_eq!(f.check("write", "src/gen/a.rs"), "ask");
        assert_eq!(f.check("write", "src/gen/keep.rs"), "deny");
        assert_eq!(f.check("shell", "git commit -m x"), "allow");
        assert_eq!(f.check("shell", "git push"), "ask");
        assert_eq!(f.check("shell", "git add . && git push --force"), "deny");
        assert_eq!(f.check("shell", "/usr/bin/git push --force"), "deny");
        assert_eq!(f.check("shell", "echo $(git push --force)"), "deny");
    }

    #[test]
    fn every_part_of_a_command_must_be_allowed() {
        let f = fixture(&["shell(cargo test *)"], &[], &[]);
        assert_eq!(f.check("shell", "cargo test"), "allow");
        assert_eq!(
            f.check("shell", "cargo test --all 2>&1 | tail -n 20"),
            "allow"
        );
        assert_eq!(f.check("shell", "cargo testx"), "ask");
        assert_eq!(f.check("shell", "cargo test && rm -rf ."), "ask");
        assert_eq!(f.check("shell", "cargo test $(rm -rf .)"), "ask");
    }

    #[test]
    fn reading_commands_are_only_trusted_where_they_are_clear() {
        let f = fixture(&["shell(cd *)"], &[], &[]);
        assert_eq!(f.check("shell", "cd src"), "allow");
        assert_eq!(f.check("shell", "cd / && cat etc/passwd"), "ask");

        let mut f = fixture(&[], &[], &[]);
        f.gate.shell = ShellKind::PowerShell;
        assert_eq!(f.check("shell", "Get-Content src/a.rs"), "allow");
        assert_eq!(f.check("shell", "git show HEAD:src/a.rs"), "allow");
        assert_eq!(f.check("shell", "cat env:SECRET"), "ask");
        fs::write(f.gate.root.join(".env"), "").unwrap();
        assert_eq!(f.check("shell", "ls -Force | cat"), "ask");
    }

    #[test]
    fn auto_mode_lists_names_anywhere_but_reads_nothing_there() {
        let mut f = fixture(&[], &[], &[]);
        let outside = f.gate.root.parent().unwrap().to_path_buf();
        let rule = |name: &str| {
            let folder = outside.join(name).display().to_string();
            vec![
                format!("read({}/**)", folder.replace('\\', "/"))
                    .parse()
                    .unwrap(),
            ]
        };
        f.gate.rules.ask = rule("asks");
        f.gate.rules.deny = rule("secret");
        f.gate.shell = ShellKind::PowerShell;
        let search = "Get-ChildItem -Path '..' -Filter 'Godot*' -Directory -Recurse \
                      -ErrorAction SilentlyContinue 2>$null | Select-Object -First 5 FullName";
        assert_eq!(f.check("shell", search), "ask");
        f.gate.set_mode(Mode::Auto);
        assert_eq!(f.check("shell", search), "allow");
        assert_eq!(f.check("shell", "Test-Path ../x"), "allow");
        for script in [
            "ls ../secret/x",
            "ls ../asks/x",
            "gc ../x.txt",
            "ls .. -Recurse | gc",
            "ls .. | Remove-Item",
        ] {
            assert_eq!(f.check("shell", script), "ask", "{script}");
        }
        // Elsewhere, this is a plain name of a file in the project.
        #[cfg(windows)]
        assert_eq!(f.check("shell", r"ls \\server\share"), "ask");
    }

    #[test]
    fn the_temporary_folder_of_commands_is_like_the_project() {
        let mut f = fixture(&[], &[], &[]);
        let temp = f.gate.root.parent().unwrap().join("temp");
        let gate = f.gate.for_agent(false);
        f.gate = gate.with_temp(Some(temp.clone()));
        let check = |f: &Fixture, name: &str| f.gate.check(&Access::Write(temp.join(name)));
        assert!(matches!(check(&f, "try.js"), Verdict::Ask { .. }));
        f.gate.set_mode(Mode::Auto);
        assert_eq!(check(&f, "try.js"), Verdict::Allow);
        let beside = Access::Write(temp.with_file_name("temporary").join("a.js"));
        assert!(matches!(f.gate.check(&beside), Verdict::Ask { .. }));
        assert!(matches!(
            check(&f, ".git/config"),
            Verdict::Ask { person: true, .. }
        ));
        assert_eq!(
            f.gate.for_agent(false).check_write(&temp.join("a")),
            Verdict::Allow
        );
        assert_ne!(
            f.gate.for_agent(true).check_write(&temp.join("a")),
            Verdict::Allow
        );
        f.gate.set_mode(Mode::Plan);
        assert!(matches!(check(&f, "try.js"), Verdict::Deny { .. }));
    }

    #[test]
    fn only_its_own_files_are_deleted_without_a_question() {
        let mut f = fixture(&[], &["edit(asks.gd)"], &[]);
        let root = f.gate.root.clone();
        let outside = root.parent().unwrap().join("outside.gd");
        let own: Vec<_> = ["test.gd", "a b.gd", "asks.gd", ".git/x"]
            .iter()
            .map(|name| root.join(name))
            .chain([outside])
            .collect();
        f.gate.set_mode(Mode::Auto);
        f.gate.shell = ShellKind::PowerShell;
        for script in [
            "Remove-Item test.gd -ErrorAction SilentlyContinue",
            "remove-item -Path 'a b.gd' -Force; del test.gd",
            "rm test.gd, ./test.gd 2>$null",
        ] {
            assert!(f.gate.only_deletes(script, &own), "{script}");
        }
        for script in [
            "Remove-Item test.gd, other.gd",
            "Remove-Item *.gd",
            "Remove-Item . -Recurse",
            "Remove-Item asks.gd",
            "Remove-Item .git/x",
            "Remove-Item ../outside.gd",
            "Remove-Item 'test.gd,a b.gd'",
            "Remove-Item test.gd -Stream x",
            "Remove-Item test.gd; cargo test",
            "Remove-Item",
            "cd ..; Remove-Item test.gd",
        ] {
            assert!(!f.gate.only_deletes(script, &own), "{script}");
        }
        f.gate.shell = ShellKind::Posix;
        assert!(f.gate.only_deletes("rm -f test.gd 'a b.gd'", &own));
        assert!(!f.gate.only_deletes("rm -rf test.gd", &own));
        f.gate.set_mode(Mode::Ask);
        assert!(!f.gate.only_deletes("rm test.gd", &own));
    }

    #[test]
    fn powershell_pipelines_that_only_read_are_allowed() {
        let mut f = fixture(&[], &[], &["shell(Get-FileHash *)"]);
        f.gate.shell = ShellKind::PowerShell;
        let root = f.gate.root.clone();
        fs::create_dir_all(root.join("src/deep")).unwrap();
        fs::write(root.join("src/deep/a.rs"), "").unwrap();
        fs::write(root.join("src/deep/.env"), "").unwrap();
        let go = format!("cd '{}'; ls src", root.display());
        let git = format!("git -C '{0}' status; git -C '{0}' ls-files", root.display());
        for script in [
            r"Get-ChildItem -Recurse -File src | Where-Object { $_.FullName -notmatch '\\target\\' } | Select-Object -ExpandProperty FullName",
            "Get-ChildItem src -Recurse -Filter *.rs | Get-Content",
            "Select-String -Path src/*/*.rs -Pattern x",
            "ls src | gc",
            "git status 2>&1 | Select-Object -First 30; git log --oneline 2>&1 | Select-Object -First 10",
            &go,
            &git,
        ] {
            assert_eq!(f.check("shell", script), "allow", "{script}");
            f.gate.set_mode(Mode::Plan);
            assert_eq!(f.check("shell", script), "allow", "{script}");
            f.gate.set_mode(Mode::Ask);
        }
        for script in [
            "Get-ChildItem src -Recurse | Get-Content",
            "Select-String -Path src/*/* -Pattern x",
            "Get-ChildItem .. -Recurse",
            "cd src; ls .",
            "ls | gc .env",
            "git -C .. status",
            "git -C . push",
            "ls src | Remove-Item",
        ] {
            assert_eq!(f.check("shell", script), "ask", "{script}");
        }
        assert_eq!(f.check("shell", "ls src | Get-FileHash a"), "deny");
    }

    #[test]
    fn guarded_files_ask_even_if_edits_are_allowed() {
        let f = fixture(&["edit"], &[], &[]);
        f.gate.grant(Grant::ProjectEdits);
        assert_eq!(f.check("write", "a.rs"), "allow");
        assert_eq!(f.check("write", ".git/hooks/pre-commit"), "ask");
        assert_eq!(f.check("write", "sub/.PONY/config.toml"), "ask");
        assert_eq!(f.check("write", "/home/u/.pony/config.toml"), "ask");
    }

    #[test]
    fn grants_cover_what_they_say() {
        let f = fixture(&[], &[], &["edit(locked)"]);
        f.gate.grant(Grant::ProjectEdits);
        f.gate.grant(Grant::Command("make all".into()));
        assert_eq!(f.check("write", "a"), "allow");
        assert_eq!(f.check("write", "locked"), "deny");
        assert_eq!(f.check("write", "/elsewhere/a"), "ask");
        assert_eq!(f.check("shell", "make all"), "allow");
        assert_eq!(f.check("shell", "make all install"), "ask");
    }

    #[test]
    fn plan_mode_changes_nothing() {
        let f = fixture(
            &["edit", "shell", "unsandboxed"],
            &[],
            &["read(private/**)"],
        );
        assert_eq!(f.check("plan", "x"), "deny");
        f.gate.set_mode(Mode::Plan);
        f.gate.grant(Grant::ProjectEdits);
        f.gate.grant(Grant::Command("make".into()));
        for (kind, target) in [
            ("write", "a"),
            ("shell", "make"),
            ("shell", "echo x > y"),
            ("outside", "git status"),
            ("read", "private/a"),
        ] {
            assert_eq!(f.check(kind, target), "deny", "{target}");
        }
        assert_eq!(f.check("read", "a"), "allow");
        assert_eq!(f.check("shell", "git status"), "allow");
        assert_eq!(f.check("plan", "x"), "ask");
    }

    #[test]
    fn accepting_edits_does_not_cover_commands_or_guarded_files() {
        let f = fixture(&[], &["edit(asks)"], &["edit(locked)"]);
        f.gate.set_mode(Mode::AcceptEdits);
        assert_eq!(f.check("write", "a"), "allow");
        assert_eq!(f.check("write", "asks"), "ask");
        assert_eq!(f.check("write", "locked"), "deny");
        assert_eq!(f.check("write", ".git/config"), "ask");
        assert_eq!(f.check("write", "/elsewhere/a"), "ask");
        assert_eq!(f.check("shell", "make"), "ask");
    }

    #[test]
    fn accepting_edits_covers_commands_that_the_sandbox_contains() {
        let mut f = fixture(&[], &["shell(npm publish *)"], &["shell(rm -rf *)"]);
        f.gate.keeps = Keeps::Everything;
        fs::write(f.gate.root.join(".env"), "").unwrap();
        assert_eq!(f.check("shell", "node sim.mjs"), "ask");
        f.gate.set_mode(Mode::AcceptEdits);
        for command in [
            "node sim.mjs",
            "node -e \"const a = `x`; f(e.key)\" > out.txt",
            "cat .gitignore; mkdir -p src/$NAME",
            "git status && make",
        ] {
            assert_eq!(f.check("shell", command), "allow", "{command}");
        }
        for command in [
            "git commit -m x",
            "make; /usr/bin/git reset --hard",
            "rm -r .git",
            "rm -r sub/.GIT/hooks",
            "echo x > .pony/config.toml",
            "node show.mjs '.env'",
            "npm publish",
        ] {
            assert_eq!(f.check("shell", command), "ask", "{command}");
        }
        assert_eq!(f.check("shell", "rm -rf src"), "deny");
        assert_eq!(f.check("outside", "node sim.mjs"), "ask");
        assert!(f.gate.for_agent(false).keeps == Keeps::Everything);
        let reader = f.gate.for_agent(true);
        let make = Access::Shell("make".into());
        assert!(matches!(reader.check(&make), Verdict::Deny { .. }));
        f.gate.set_mode(Mode::Plan);
        assert_eq!(f.check("shell", "make"), "deny");
    }

    #[cfg(unix)]
    #[test]
    fn auto_mode_trusts_a_sandbox_that_only_lets_commands_read() {
        let mut f = fixture(&[], &["shell(npm publish *)"], &[]);
        f.gate.keeps = Keeps::Changes;
        fs::write(f.gate.root.join(".env"), "").unwrap();
        let harmless = "sed -n '5,9p' a.log; python3 -c 'print(1)' > out.txt";
        f.gate.set_mode(Mode::AcceptEdits);
        assert_eq!(f.check("shell", harmless), "ask");
        f.gate.set_mode(Mode::Auto);
        assert_eq!(f.check("shell", harmless), "allow");
        for command in [
            "sort /etc/hosts",
            "sort .env",
            "git commit -m x",
            "npm publish",
        ] {
            assert_eq!(f.check("shell", command), "ask", "{command}");
        }
        assert_eq!(f.check("outside", harmless), "ask");
    }

    #[test]
    fn going_to_the_project_folder_changes_nothing() {
        let f = fixture(&["shell(node *)"], &[], &[]);
        let root = f.gate.root.display().to_string();
        if !cfg!(windows) {
            assert_eq!(f.check("shell", &format!("cd {root}; node a.js")), "allow");
        }
        assert_eq!(f.check("shell", "cd . && node a.js"), "allow");
        assert_eq!(f.check("shell", "cd .. && node a.js"), "ask");
        assert_eq!(f.check("shell", "cd . && cd .. && cat a"), "ask");
    }

    #[test]
    fn leaving_the_sandbox_needs_its_own_rule() {
        let mut f = fixture(
            &["shell", "unsandboxed(cargo fetch *)"],
            &[],
            &["shell(git push --force*)"],
        );
        f.gate.user_folder = Some("/home/me".into());
        assert_eq!(f.check("shell", "npm install"), "allow");
        assert_eq!(f.check("outside", "npm install"), "ask");
        assert_eq!(f.check("outside", "git status"), "ask");
        assert_eq!(f.check("outside", "cargo fetch"), "allow");
        // Small models often ask for this without a reason.
        assert_eq!(f.check("outside", "ls src"), "allow");
        assert_eq!(f.check("outside", "cat .env"), "ask");
        assert_eq!(f.check("outside", "cargo fetch && npm install"), "ask");
        assert_eq!(f.check("outside", "git push --force"), "deny");
        f.gate.grant(Grant::Command("npm install".into()));
        assert_eq!(f.check("outside", "npm install"), "ask");
    }

    #[test]
    fn notes_ask_unless_a_rule_allows_them() {
        assert_eq!(fixture(&[], &[], &[]).check("memory", ""), "ask");
        assert_eq!(fixture(&["memory"], &[], &[]).check("memory", ""), "allow");
        assert!("memory(x)".parse::<Rule>().is_err());
    }

    #[test]
    fn mcp_tools_ask() {
        let f = fixture(&["mcp(github/get_*)"], &[], &["mcp(github/get_token)"]);
        assert_eq!(f.check("mcp", "github/get_issue"), "allow");
        assert_eq!(f.check("mcp", "github/get_token"), "deny");
        assert_eq!(f.check("mcp", "github/delete"), "ask");
        f.gate.grant(Grant::Mcp("github/delete".into()));
        assert_eq!(f.check("mcp", "github/delete"), "allow");
        f.gate.set_mode(Mode::Plan);
        assert_eq!(f.check("mcp", "github/get_issue"), "ask");
    }

    #[test]
    fn each_site_asks_once() {
        let f = fixture(&["fetch(*.rust-lang.org)"], &[], &["fetch(evil.org)"]);
        assert_eq!(f.check("fetch", "doc.rust-lang.org"), "allow");
        assert_eq!(f.check("fetch", "rust-lang.org.evil.com"), "ask");
        assert_eq!(f.check("fetch", "evil.org"), "deny");
        f.gate.grant(Grant::Fetch("docs.rs".into()));
        assert_eq!(f.check("fetch", "docs.rs"), "allow");
        assert_eq!(f.check("fetch", "docs.rs:8080"), "ask");
    }

    #[test]
    fn a_general_read_rule_does_not_cover_secrets() {
        let f = fixture(&["read"], &[], &[]);
        assert_eq!(f.check("read", "/etc/hosts"), "allow");
        assert_eq!(f.check("read", ".env"), "ask");
        let f = fixture(&["read(.env)"], &[], &[]);
        assert_eq!(f.check("read", ".env"), "allow");
    }

    #[test]
    fn invalid_rules_are_reported() {
        for text in ["", "write(x)", "shell()", "shell(x", "read([)"] {
            assert!(text.parse::<Rule>().is_err(), "{text}");
        }
    }
}

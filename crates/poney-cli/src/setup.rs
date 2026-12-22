//! Everything that happens before a session starts.

use std::{
    env, fs,
    io::{self, IsTerminal, Write},
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    sync::Arc,
};

use anyhow::{Context, bail};
use poney_engine::{
    Approvals, Checkpoints, Gate, Settings, Thread, ThreadConfig,
    settings::{self, SandboxSettings},
};
use poney_protocol::{Command, Effort, now_ms};
use poney_providers::{MODELS, Provider, anthropic::Anthropic};
use poney_sandbox::{Options as SandboxOptions, Sandbox};
use poney_store::{SessionSummary, Store};
use poney_tools::{Shell, ToolContext, builtin, paths};

use crate::{Options, auth, text};

pub struct Folders {
    /// Poney's own folder.
    pub home: PathBuf,
    /// The project folder.
    pub root: PathBuf,
}

impl Folders {
    pub fn find(cwd: Option<&Path>) -> anyhow::Result<Self> {
        let home = match env::var_os("PONEY_HOME").filter(|value| !value.is_empty()) {
            Some(home) => home.into(),
            None => dirs::home_dir()
                .context("cannot find your home folder")?
                .join(".poney"),
        };
        fs::create_dir_all(&home)
            .with_context(|| format!("cannot create the folder {}", home.display()))?;
        let root = match cwd {
            Some(folder) => folder.into(),
            None => env::current_dir()?,
        };
        Ok(Folders {
            home: folder(&home)?,
            root: folder(&root)?,
        })
    }

    pub fn store(&self) -> Store {
        Store::new(self.home.join("sessions"))
    }
}

fn folder(path: &Path) -> anyhow::Result<PathBuf> {
    let found = paths::canonical(path).ok().filter(|path| path.is_dir());
    found.with_context(|| format!("there is no folder {}", path.display()))
}

/// Starts threads, all with the same options.
pub struct Session {
    pub folders: Folders,
    pub settings: Settings,
    options: Options,
    provider: Arc<dyn Provider>,
    resume: Option<String>,
    /// `None` if commands run without limits.
    pub sandbox: Option<Arc<Sandbox>>,
}

impl Session {
    pub fn prepare(mut folders: Folders, options: Options) -> anyhow::Result<Self> {
        let store = folders.store();
        let resume = if options.continue_latest {
            let latest = store.latest_in(&folders.root)?;
            Some(latest.context("there is no session to continue in this folder")?)
        } else {
            match options.resume.as_deref() {
                None => None,
                Some("") => Some(pick(&folders)?),
                Some(query) => Some(store.resolve(query)?),
            }
        };
        if let Some(id) = &resume {
            // The conversation is about the files in its own folder.
            let cwd = store.read(id)?.meta.cwd;
            let own = folder(&cwd).context("the folder of the session is gone")?;
            if options.cwd.is_some() && own != folders.root {
                bail!("the session belongs to {}", own.display());
            }
            folders.root = own;
        }
        let mut settings = Settings::load(&folders.home, &folders.root)?;
        settings.rules.allow.extend(options.allow.iter().cloned());
        settings.rules.deny.extend(options.deny.iter().cloned());
        settings.max_cost_usd = options.max_cost.or(settings.max_cost_usd);
        let sandbox = match settings.sandbox.enabled && !options.no_sandbox {
            false => None,
            true => match open_sandbox(&folders, &settings) {
                Ok(sandbox) => Some(Arc::new(sandbox)),
                Err(reason) => {
                    settings.warnings.push(format!(
                        "Commands run without a sandbox, so check them well before you allow \
                         them. Reason: {reason}."
                    ));
                    None
                }
            },
        };
        Ok(Session {
            sandbox,
            provider: Arc::new(Anthropic::new(auth::client(settings.base_url.as_deref())?)),
            folders,
            settings,
            options,
            resume,
        })
    }

    fn config(&self, approvals: Approvals, model: String, effort: Effort) -> ThreadConfig {
        let shell = shell(&self.settings);
        let sandbox = self.sandbox.as_deref();
        let Folders { home, root } = &self.folders;
        let rules = self.settings.rules.clone();
        let gate = Gate::new(root.clone(), home.clone(), shell.kind, rules);
        gate.set_mode(self.options.mode.unwrap_or_default());
        let checkpoints = self
            .settings
            .checkpoints
            .then(|| Checkpoints::new(home, root));
        let checkpoints = checkpoints.flatten();
        let hidden = auth::SECRET_VARIABLES.map(String::from).to_vec();
        ThreadConfig {
            provider: self.provider.clone(),
            store: self.folders.store(),
            home: home.clone(),
            model,
            effort,
            tools: builtin(&shell, sandbox),
            gate: Arc::new(gate),
            checkpoints,
            context: ToolContext::new(root.clone(), shell, hidden)
                .with_sandbox(self.sandbox.clone()),
            approvals,
            context_tokens: self.settings.context_tokens,
            max_requests: self.options.max_turns,
            max_cost_usd: self.settings.max_cost_usd,
        }
    }

    /// Starts the session that the options ask for.
    pub fn start(&self, approvals: Approvals) -> anyhow::Result<Thread> {
        let Options { model, effort, .. } = &self.options;
        let Some(id) = &self.resume else {
            let model = model.clone().or_else(|| self.settings.model.clone());
            let model = model.unwrap_or_else(|| MODELS[0].id.into());
            let effort = effort.or(self.settings.effort).unwrap_or_default();
            return self.start_new(approvals, model, effort);
        };
        // A session goes on with the model it last used, unless the user names another one.
        let config = self.config(approvals, String::new(), Effort::default());
        let thread = Thread::resume(config, id)?;
        if model.is_some() || effort.is_some() {
            thread.send(Command::Configure {
                model: model.clone(),
                effort: *effort,
            });
        }
        Ok(thread)
    }

    pub fn start_new(
        &self,
        approvals: Approvals,
        model: String,
        effort: Effort,
    ) -> anyhow::Result<Thread> {
        Ok(Thread::start(self.config(approvals, model, effort))?)
    }
}

fn shell(settings: &Settings) -> Shell {
    match &settings.shell {
        Some(program) => Shell::new(program.clone()),
        None => Shell::detect(),
    }
}

fn open_sandbox(folders: &Folders, settings: &Settings) -> Result<Sandbox, String> {
    let find = |path: &PathBuf| {
        let path = match (path.strip_prefix("~"), dirs::home_dir()) {
            (Ok(rest), Some(home)) => home.join(rest),
            _ => folders.root.join(path),
        };
        folder(&path).map_err(|error| format!("{error:#}, which the sandbox settings name"))
    };
    let SandboxSettings {
        write,
        read,
        network,
        ..
    } = &settings.sandbox;
    // The user trusts what this folder's settings say, so commands must not be able to add some.
    if settings::is_trusted(&folders.home, &folders.root).unwrap_or(true) {
        let _ = fs::create_dir(folders.root.join(".poney"));
    }
    Sandbox::new(SandboxOptions {
        root: folders.root.clone(),
        home: folders.home.clone(),
        write: write.iter().map(find).collect::<Result<_, _>>()?,
        read: read.iter().map(find).collect::<Result<_, _>>()?,
        network: *network,
    })
}

/// `poney sandbox`: says what the sandbox does here, or runs a command in it.
pub fn sandbox(folders: &Folders, command: &str) -> anyhow::Result<ExitCode> {
    let settings = Settings::load(&folders.home, &folders.root)?;
    let sandbox = open_sandbox(folders, &settings).map_err(anyhow::Error::msg);
    let sandbox = sandbox.context("the sandbox does not work here")?;
    if command.is_empty() {
        println!("The sandbox works here. Commands can write only to:");
        println!("  {}", folders.root.display());
        for folder in &settings.sandbox.write {
            println!("  {}", folder.display());
        }
        println!("  a temporary folder of their own");
        if sandbox.limits_reading() {
            println!("In your own folder, they can read only the project and development tools.");
        }
        match sandbox.blocks_network() {
            true => println!("They have no network."),
            false => println!("They can use the network."),
        }
        if !settings.sandbox.enabled {
            println!("Your settings turn it off.");
        }
        return Ok(ExitCode::SUCCESS);
    }
    let _guard = sandbox.prepare()?;
    let mut command = shell(&settings)
        .command(command, &folders.root, Some(&sandbox))
        .into_std();
    for name in auth::SECRET_VARIABLES {
        command.env_remove(name);
    }
    let status = command.stdin(Stdio::null()).status()?;
    let code = status.code().and_then(|code| u8::try_from(code).ok());
    Ok(ExitCode::from(code.unwrap_or(1)))
}

/// Lets the user choose one of the folder's sessions.
fn pick(folders: &Folders) -> anyhow::Result<String> {
    let mut sessions = folders.store().list()?;
    sessions.retain(|session| session.cwd == folders.root);
    if sessions.is_empty() {
        bail!("there is no session to resume in this folder");
    }
    if !io::stdin().is_terminal() {
        bail!("name the session to resume. `poney sessions` lists them");
    }
    sessions.truncate(20);
    for (index, session) in sessions.iter().enumerate() {
        println!("{:>3}  {}", index + 1, describe(session));
    }
    print!("Resume which session? [1] ");
    io::stdout().flush()?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer)?;
    let number = match answer.trim() {
        "" => 1,
        text => text.parse::<usize>().context("that is not a number")?,
    };
    let chosen = number.checked_sub(1).and_then(|index| sessions.get(index));
    Ok(chosen.context("there is no such session")?.id.clone())
}

fn describe(session: &SessionSummary) -> String {
    let title = session.name.as_ref().unwrap_or(&session.preview);
    let title = text::shorten(&text::printable(title), 60);
    format!("{:>8}  {title}", age(session.updated_ms))
}

fn age(at_ms: u64) -> String {
    let minutes = now_ms().saturating_sub(at_ms) / 60_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes} min"),
        60..1440 => format!("{} h", minutes / 60),
        _ => format!("{} d", minutes / 1440),
    }
}

pub fn print_sessions(folders: &Folders, all: bool) -> anyhow::Result<()> {
    let mut sessions = folders.store().list()?;
    sessions.retain(|session| all || session.cwd == folders.root);
    if sessions.is_empty() {
        println!("No sessions.");
    }
    for session in sessions {
        print!("{}  {}", session.id, describe(&session));
        match all {
            true => println!("  ({})", session.cwd.display()),
            false => println!(),
        }
    }
    Ok(())
}

pub fn trust(folders: &Folders, trust: bool) -> anyhow::Result<()> {
    settings::set_trusted(&folders.home, &folders.root, trust)?;
    let root = folders.root.display();
    match trust {
        true => println!(
            "Trusted {root}. Its .poney/config.toml can now allow tool calls and choose the \
             model, shell and cost limit."
        ),
        false => println!("No longer trusting {root}."),
    }
    Ok(())
}

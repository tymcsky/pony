//! The `pony` program.

mod auth;
mod config;
mod daemon;
mod doctor;
mod export;
mod headless;
mod hint;
mod models;
mod phones;
mod projects;
mod pulls;
mod schedule;
mod secrets;
mod setup;
mod streams;
#[cfg(windows)]
mod terminal_path;
mod text;
mod tui;

use std::{
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};

use anyhow::{Context, bail};
use clap::{Args, Parser, Subcommand};
use pony_engine::{Projects, Rule};
use pony_protocol::{Effort, Mode};
use pony_tools::Attached;

use headless::OutputFormat;
use setup::{Folders, Lanes, Session};

/// Differs for each commit that Pony is built from.
const VERSION: &str = env!("PONY_VERSION");

/// Pony, a coding agent for the terminal.
///
/// Without options it starts an interactive session in the current folder.
#[derive(Parser)]
#[command(name = "pony", version = VERSION, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    options: Options,
}

#[derive(Args, Default)]
pub struct Options {
    /// Answer one prompt and exit. Text from standard input is added to the prompt
    #[arg(short, long, value_name = "PROMPT", num_args = 0..=1, default_missing_value = "")]
    print: Option<String>,

    /// What --print writes
    #[arg(long, value_enum, default_value_t, value_name = "FORMAT")]
    output: OutputFormat,

    /// Continue the latest session of this folder
    #[arg(short, long = "continue", conflicts_with = "resume")]
    continue_latest: bool,

    /// Continue a session, given by its name or by a part of its identifier
    #[arg(short, long, value_name = "SESSION", num_args = 0..=1, default_missing_value = "")]
    resume: Option<String>,

    /// Go on in a copy, and leave the session that --continue or --resume names as it is
    #[arg(long)]
    branch: bool,

    /// Work in a new copy of the project, so that nothing changes there until you use /merge
    #[arg(long, conflicts_with_all = ["continue_latest", "resume"])]
    copy: bool,

    /// Work in this project, given by its name or identifier. Without it, a new session belongs to
    /// the project of the current folder, if there is exactly one
    #[arg(long, value_name = "PROJECT", conflicts_with_all = ["continue_latest", "resume"])]
    project: Option<String>,

    /// The model to use
    #[arg(short, long)]
    model: Option<String>,

    /// How hard the model works: low, medium, high, xhigh or max
    #[arg(short, long)]
    effort: Option<Effort>,

    /// What is allowed without asking: ask, accept-edits, plan or auto
    #[arg(long)]
    mode: Option<Mode>,

    /// Run commands without the sandbox
    #[arg(long)]
    no_sandbox: bool,

    /// Allow calls that match a rule, such as 'shell(cargo test *)' or 'edit(src/**)'
    #[arg(long, value_name = "RULE")]
    allow: Vec<Rule>,

    /// Never allow calls that match a rule
    #[arg(long, value_name = "RULE")]
    deny: Vec<Rule>,

    /// Attach a file to the first message: a picture, a PDF, a text or anything else
    #[arg(long, value_name = "FILE", alias = "image")]
    attach: Vec<PathBuf>,

    /// Work in this folder instead of the current one
    #[arg(short = 'C', long, value_name = "FOLDER")]
    cwd: Option<PathBuf>,

    /// Stop each turn after this many model requests
    #[arg(long, value_name = "COUNT")]
    max_turns: Option<u32>,

    /// Stop when the session has cost this many dollars
    #[arg(long, value_name = "DOLLARS")]
    max_cost: Option<f64>,
}

#[derive(Subcommand)]
enum Command {
    /// List saved sessions
    Sessions {
        /// Include the sessions of other folders
        #[arg(short, long)]
        all: bool,
    },
    /// Write a session as Markdown
    Export {
        /// The session, given by its name or by a part of its identifier. The latest one of this
        /// folder if it is missing
        session: Option<String>,
        /// The file to write. Without it, the text goes to standard output
        #[arg(short, long, value_name = "FILE")]
        output: Option<PathBuf>,
    },
    /// Check that everything Pony needs works here
    Doctor,
    /// Manage the background process, which holds the sessions of the desktop app
    Daemon {
        #[command(subcommand)]
        action: daemon::Action,
    },
    /// Manage the API key
    Auth {
        #[command(subcommand)]
        action: auth::Action,
    },
    /// Let the settings of the current folder loosen permissions
    Trust {
        /// No longer trust the folder
        #[arg(long)]
        remove: bool,
    },
    /// Show whether commands are sandboxed here, or run one command in the sandbox
    Sandbox {
        /// Keep commands off the network on Windows. This shows what it changes, and needs the
        /// approval of an administrator once
        #[arg(long, conflicts_with_all = ["remove", "command"])]
        setup: bool,
        /// Undo --setup
        #[arg(long, conflicts_with = "command")]
        remove: bool,
        /// Do not ask before --setup or --remove
        #[arg(long, conflicts_with = "command")]
        yes: bool,
        /// The command, for the shell that Pony uses
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        command: Vec<String>,
    },
    /// Show or change your settings. The desktop app has the same ones
    Config {
        #[command(subcommand)]
        action: Option<config::Action>,
    },
    /// Start, stop and add models on this computer
    Models {
        #[command(subcommand)]
        action: Option<models::Action>,
    },
    /// Use Pony from a phone. The desktop app can do this too
    Phone {
        #[command(subcommand)]
        action: Option<phones::Action>,
    },
    /// Show, make or delete projects, which give sessions common instructions and files
    Project {
        #[command(subcommand)]
        action: Option<projects::Action>,
    },
    /// Show, add or change tasks that start a session at set times. The desktop app can do this too
    Schedule {
        #[command(subcommand)]
        action: Option<schedule::Action>,
    },
    /// Show which MCP servers work here, and their tools
    Mcp {
        #[command(subcommand)]
        action: Option<config::McpAction>,
    },
    /// Let terminals find this program. The installer of the desktop app uses it
    #[cfg(windows)]
    #[command(hide = true)]
    TerminalPath {
        /// Undo it
        #[arg(long)]
        remove: bool,
    },
    /// Print the JSON Schema of commands and events
    #[command(hide = true)]
    Schema,
}

fn main() -> ExitCode {
    // On Windows, Pony starts itself to put a command into the sandbox.
    let mut args = std::env::args_os().skip(1);
    if args
        .next()
        .is_some_and(|first| first == pony_sandbox::HELPER)
    {
        match pony_sandbox::run_helper(args) {
            Ok(code) => std::process::exit(code),
            Err(error) => {
                eprintln!("The sandbox cannot start the command: {error}");
                return ExitCode::FAILURE;
            }
        }
    }
    streams::keep_to_this_process();
    main_loop()
}

#[tokio::main]
async fn main_loop() -> ExitCode {
    match run(Cli::parse()).await {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error:#}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> anyhow::Result<ExitCode> {
    let folders = Folders::find(cli.options.cwd.as_deref())?;
    match cli.command {
        Some(Command::Sessions { all }) => setup::print_sessions(&folders, all)?,
        Some(Command::Export { session, output }) => {
            setup::export(&folders, session.as_deref(), output.as_deref())?;
        }
        Some(Command::Doctor) => return doctor::run(&folders).await,
        Some(Command::Daemon { action }) => return daemon::run(&folders, &action).await,
        Some(Command::Auth { action }) => auth::run(&action)?,
        Some(Command::Trust { remove }) => setup::trust(&folders, !remove)?,
        Some(Command::Sandbox {
            setup,
            remove,
            yes,
            command,
        }) => match setup || remove {
            true => setup::sandbox_setup(&folders, remove, yes)?,
            false => return setup::sandbox(&folders, &command.join(" ")),
        },
        Some(Command::Mcp { action }) => match action {
            None => return setup::mcp(&folders).await,
            Some(action) => config::mcp(&folders, action).await?,
        },
        Some(Command::Config { action }) => {
            let action = action.unwrap_or(config::Action::List);
            println!("{}", text::printable(&config::run(&folders.home, &action)?));
        }
        Some(Command::Models { action }) => {
            models::run(&folders, &action.unwrap_or(models::Action::List)).await?;
        }
        Some(Command::Phone { action }) => {
            phones::run(&folders.home, &action.unwrap_or(phones::Action::Status)).await?;
        }
        Some(Command::Project { action }) => {
            let action = action.unwrap_or(projects::Action::List);
            println!(
                "{}",
                text::printable(&projects::run(&folders, action).await?)
            );
        }
        Some(Command::Schedule { action }) => {
            let action = action.unwrap_or(schedule::Action::List);
            if let schedule::Action::Open { task } = &action {
                let session = schedule::take(&folders, task).await?;
                let options = Options {
                    mode: Some(session.mode),
                    resume: Some(session.session_id),
                    ..Options::default()
                };
                return start(folders, options).await;
            }
            println!("{}", schedule::run(&folders, action).await?);
        }
        #[cfg(windows)]
        Some(Command::TerminalPath { remove }) => terminal_path::run(remove)?,
        Some(Command::Schema) => {
            println!(
                "{}",
                serde_json::to_string_pretty(&pony_protocol::schema())?
            );
        }
        None => return start(folders, cli.options).await,
    }
    Ok(ExitCode::SUCCESS)
}

async fn start(folders: Folders, mut options: Options) -> anyhow::Result<ExitCode> {
    let interactive = options.print.is_none();
    if interactive && !(io::stdin().is_terminal() && io::stdout().is_terminal()) {
        bail!("an interactive session needs a terminal. Use `pony -p \"...\"` in scripts");
    }
    let prompt = match &options.print {
        Some(prompt) => headless::read_prompt(prompt)?,
        None => String::new(),
    };
    let output = options.output;
    let mut attached = Attached::default();
    for path in &options.attach {
        let added = attached.add(path).map_err(anyhow::Error::msg);
        added.context("cannot attach the file")?;
    }
    if interactive {
        schedule::wake(&folders.home);
    }
    if options.project.is_none() && !options.continue_latest && options.resume.is_none() {
        let own = Projects::new(&folders.home).of_folder(&folders.root);
        options.project = Some(own.map_err(anyhow::Error::msg)?.id);
    }
    if let Some(name) = &options.project {
        let project = Projects::new(&folders.home).named(name);
        options.copy |= project.map_err(anyhow::Error::msg)?.text.copy;
    }
    let session = Session::prepare(folders, options, &Lanes::default()).await?;
    match interactive {
        true => tui::run(session, attached).await,
        false => headless::run(session, prompt, attached, output).await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_consistent() {
        Cli::command().debug_assert();
    }
}

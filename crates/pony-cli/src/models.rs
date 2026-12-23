//! The models that Pony can start on this computer.

use std::{path::PathBuf, time::Duration};

use anyhow::{Context, bail};
use clap::Subcommand;
use pony_engine::Settings;
use pony_local::{LocalServers, Startable};
use pony_protocol::daemon::{LocalModel, LocalState, LocalStatus};
use tokio::time::sleep;

use crate::{
    config,
    setup::{self, Folders},
    text,
};

/// Reading a large model from a disk takes a while.
const LOAD_LIMIT: Duration = Duration::from_secs(600);

#[derive(Subcommand)]
pub enum Action {
    /// Show the models that Pony can start, and what runs
    List,
    /// Start a model, in place of the one that runs at its address
    Start { name: String },
    /// Stop a model
    Stop { name: String },
    /// Use a model for new sessions
    Use { name: String },
    /// Show what the server of a model wrote last
    Log { name: String },
    /// Add a model with the command that starts its server: llama-server, Ollama, vLLM, LM Studio
    /// or any other
    Add {
        name: String,
        /// A script with the command, such as start-model.cmd
        #[arg(long, value_name = "FILE", conflicts_with = "command")]
        script: Option<PathBuf>,
        /// The command and its options
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// Remove a model from the settings. Its files stay
    Remove { name: String },
}

pub fn servers(home: &std::path::Path) -> LocalServers {
    LocalServers::new(home.join("local"))
}

pub fn find(settings: &Settings, name: &str) -> Result<Startable, String> {
    let mut models = settings.startable().into_iter();
    models.find(|model| model.name == name).ok_or_else(|| {
        format!("The settings have no model {name} with a server that Pony can start.")
    })
}

pub async fn status(servers: &LocalServers, settings: &Settings) -> LocalStatus {
    let models = settings.startable();
    let (models, gpu) = tokio::join!(servers.status(&models), pony_local::gpu());
    let programs = settings.models.values();
    let programs = programs.filter_map(|own| own.server.as_ref());
    LocalStatus {
        models,
        llama_server: pony_local::llama_server(programs),
        gpu,
    }
}

fn describe(model: &LocalModel) -> String {
    let state = match (model.state, &model.instead, &model.problem) {
        (LocalState::Running, ..) => {
            let room = model
                .context
                .map(|size| format!(", {size} tokens for each conversation"));
            let slots = model.slots.map(|slots| format!(", {slots} at once"));
            let offers = model.offers.as_ref().map(|names| match &names[..] {
                [] => ", but its server has no models yet. Download it there first, for example \
                       with `ollama pull`"
                    .to_owned(),
                _ => format!(
                    ", but its server has no model with this name. It has {}. Choose one with \
                     `pony config set models.{}.model <name>`",
                    names.join(", "),
                    model.name
                ),
            });
            [room, slots, offers]
                .into_iter()
                .flatten()
                .fold("runs".to_owned(), |all, part| all + &part)
        }
        (LocalState::Starting, ..) => "is loading".into(),
        (_, Some(other), _) => format!("stopped ({other} runs at its address)"),
        (_, None, Some(problem)) => format!("ended by itself:\n{problem}"),
        (_, None, None) => "stopped".into(),
    };
    text::printable(&format!("{}  {}  {state}", model.name, model.url))
}

pub async fn list(folders: &Folders) -> anyhow::Result<String> {
    let settings = config::of_user(&folders.home)?;
    let LocalStatus { models, gpu, .. } = status(&servers(&folders.home), &settings).await;
    let mut lines: Vec<_> = models.iter().map(describe).collect();
    if lines.is_empty() {
        lines.push("No models. Add one with `pony models add <name> --script <file>`.".into());
    }
    if let Some(gpu) = gpu {
        let (used, total) = (gpu.used_mb as f64 / 1024.0, gpu.total_mb as f64 / 1024.0);
        lines.push(format!("{}: {used:.1} of {total:.1} GB in use", gpu.name));
    }
    Ok(lines.join("\n"))
}

/// Starts a model without waiting until it is loaded.
pub async fn begin(folders: &Folders, name: &str) -> anyhow::Result<String> {
    launch(folders, name).await?;
    Ok(format!("Loading {name}. /models shows when it is ready."))
}

async fn launch(folders: &Folders, name: &str) -> anyhow::Result<(Settings, LocalServers)> {
    let settings = config::of_user(&folders.home)?;
    let model = find(&settings, name).map_err(anyhow::Error::msg)?;
    let servers = servers(&folders.home);
    let hidden = setup::hidden_variables(&settings);
    let started = servers.start(&model, &hidden).await;
    started.map_err(anyhow::Error::msg)?;
    Ok((settings, servers))
}

pub async fn stop(folders: &Folders, name: &str) -> anyhow::Result<String> {
    let settings = config::of_user(&folders.home)?;
    let model = find(&settings, name).map_err(anyhow::Error::msg)?;
    let servers = servers(&folders.home);
    let status = servers.status(&settings.startable()).await;
    let own = status.iter().find(|status| status.name == name);
    if let Some(other) = own.and_then(|own| own.instead.as_ref()) {
        bail!("{name} does not run. At its address runs {other}");
    }
    let stopped = servers.stop(&model).await;
    stopped.map_err(anyhow::Error::msg)?;
    Ok(format!("Stopped {name}."))
}

/// Starts a model, and returns once it can be used.
async fn start(folders: &Folders, name: &str) -> anyhow::Result<LocalModel> {
    let (settings, servers) = launch(folders, name).await?;
    let models = settings.startable();
    let wait = async {
        loop {
            let all = servers.status(&models).await;
            let own = all.into_iter().find(|own| own.name == name);
            let own = own.context("the model is gone")?;
            match (own.state, &own.problem) {
                (LocalState::Running, _) => return Ok(own),
                (LocalState::Starting, _) => sleep(Duration::from_millis(500)).await,
                (_, Some(problem)) => bail!("{name} ended by itself:\n{problem}"),
                (_, None) => bail!("{name} was stopped"),
            }
        }
    };
    let done = tokio::time::timeout(LOAD_LIMIT, wait).await;
    done.with_context(|| format!("{name} is still loading"))?
}

pub async fn run(folders: &Folders, action: &Action) -> anyhow::Result<()> {
    let home = &folders.home;
    let has = |name: &str| anyhow::Ok(config::of_user(home)?.models.contains_key(name));
    match action {
        Action::List => println!("{}", list(folders).await?),
        Action::Start { name } => {
            println!("Loading {name} ...");
            println!("{}", describe(&start(folders, name).await?));
        }
        Action::Stop { name } => println!("{}", stop(folders, name).await?),
        Action::Use { name } => {
            if !has(name)? {
                bail!("the settings have no model {name}");
            }
            config::set(home, &["model"], name.as_str().into())?;
            println!("New sessions use {name}.");
        }
        Action::Log { name } => println!("{}", text::printable(&servers(home).log(name))),
        Action::Add {
            name,
            script,
            command,
        } => {
            if has(name)? {
                bail!("there is a model {name} already");
            }
            let text = command.iter().map(|word| pony_local::quote(word));
            let text = match &command[..] {
                [] if script.is_none() => {
                    bail!("name a script with --script, or the command after --")
                }
                // The whole command in quotes, as for a shell.
                [only] => only.clone(),
                _ => text.collect::<Vec<_>>().join(" "),
            };
            let found = config::read_command(script.as_ref(), &text);
            let found = found.map_err(anyhow::Error::msg)?;
            config::set(home, &["models", name], found.table)?;
            println!("Added {name}. Start it with `pony models start {name}`.");
            for note in found.notes {
                println!("{note}");
            }
        }
        Action::Remove { name } => {
            if !has(name)? {
                bail!("the settings have no model {name}");
            }
            config::set(home, &["models", name], serde_json::Value::Null)?;
            println!("Removed {name} from the settings.");
        }
    }
    Ok(())
}

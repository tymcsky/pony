//! `pony doctor`: checks everything that Pony needs, and says what to do about problems.

use std::process::ExitCode;

use pony_engine::{Checkpoints, Memory, Settings, Skills, settings};
use pony_providers::MODELS;
use tokio::time::{Duration, timeout};

use crate::{
    auth,
    setup::{self, Folders},
};

const TIME_LIMIT: Duration = Duration::from_secs(20);

#[derive(Default)]
struct Report {
    failed: bool,
}

impl Report {
    fn good(&self, name: &str, text: impl AsRef<str>) {
        print("ok", name, text.as_ref());
    }

    /// Something that works, but not as well as it could.
    fn weak(&self, name: &str, text: impl AsRef<str>) {
        print("note", name, text.as_ref());
    }

    fn bad(&mut self, name: &str, text: impl AsRef<str>) {
        self.failed = true;
        print("FAIL", name, text.as_ref());
    }
}

fn print(mark: &str, name: &str, text: &str) {
    let text = crate::text::printable(text);
    let text = text.trim().replace('\n', "\n                    ");
    println!("{mark:<5} {name:<13} {text}");
}

pub async fn run(folders: &Folders) -> anyhow::Result<ExitCode> {
    let mut report = Report::default();
    let system = (std::env::consts::OS, std::env::consts::ARCH);
    let version = crate::VERSION;
    report.good("pony", format!("{version} on {} ({})", system.0, system.1));
    report.good("folder", folders.root.display().to_string());

    let settings = match Settings::load(&folders.home, &folders.root) {
        Ok(settings) => settings,
        Err(error) => {
            report.bad("settings", error.to_string());
            return Ok(ExitCode::FAILURE);
        }
    };
    let trusted = settings::is_trusted(&folders.home, &folders.root).unwrap_or(false);
    let trust = if trusted { "trusted" } else { "not trusted" };
    let home = folders.home.display();
    report.good("settings", format!("{home}, this folder is {trust}"));
    for warning in &settings.warnings {
        report.weak("settings", warning);
    }

    let shell = setup::shell(&settings);
    match which::which(&shell.program) {
        Ok(path) => report.good("shell", path.display().to_string()),
        Err(_) => report.bad(
            "shell",
            format!("there is no program {}", shell.program.display()),
        ),
    }
    match (settings.checkpoints, which::which("git")) {
        (false, _) => report.weak("undo", "turned off in the settings"),
        (true, Err(_)) => report.bad("undo", "needs Git, which is not installed"),
        (true, Ok(_)) => match Checkpoints::new(&folders.home, &folders.root) {
            Some(_) => report.good("undo", "saves the files before each turn"),
            None => report.weak(
                "undo",
                "does not work here, because this folder holds more than one project",
            ),
        },
    }

    let user = dirs::home_dir();
    let skills = Skills::load(&folders.home, user.as_deref(), &folders.root);
    if settings.sandbox.enabled {
        match setup::open_sandbox(folders, &settings, &skills, None) {
            Ok(sandbox) if sandbox.blocks_network() => match sandbox.pipe_problem() {
                None => report.good("sandbox", "limits files and the network"),
                Some(problem) => {
                    let limits = "limits files and the network, but also programs such as Node.js";
                    report.weak("sandbox", format!("{limits}: {problem}"));
                }
            },
            Ok(sandbox) => {
                let reason = sandbox.network_problem().unwrap_or("the settings allow it");
                let text = format!("limits files, but not the network: {reason}");
                report.weak("sandbox", text);
            }
            Err(reason) => report.bad("sandbox", reason),
        }
    } else {
        report.weak("sandbox", "turned off in the settings");
    }

    match pony_tools::find_browser() {
        Some(path) => report.good("browser", format!("opens pages with {}", path.display())),
        None => report.weak(
            "browser",
            "Pony cannot look at the pages it makes. Install Chrome, Edge or Chromium",
        ),
    }

    model(&settings, &mut report).await;
    other_models(&settings, &mut report).await;

    report.good("skills", format!("{} found", skills.all.len()));
    for warning in &skills.warnings {
        report.weak("skills", warning);
    }
    if settings.memory {
        let memory = Memory::new(&folders.home, &folders.root);
        let count = memory.notes().lines().count();
        report.good("memory", format!("{count} notes about this project"));
    }
    if !settings.mcp.is_empty() {
        let servers = setup::connect(folders, &settings).await;
        for server in servers.status() {
            match &server.tools {
                Ok(tools) => report.good("mcp", format!("{}: {} tools", server.name, tools.len())),
                Err(error) => report.bad("mcp", format!("{}: {error}", server.name)),
            }
        }
        servers.close().await;
    }
    match folders.store().list() {
        Ok(sessions) => report.good("sessions", format!("{} saved", sessions.len())),
        Err(error) => report.bad("sessions", error.to_string()),
    }
    Ok(match report.failed {
        true => ExitCode::FAILURE,
        false => ExitCode::SUCCESS,
    })
}

/// Asks the servers of the models that are not on the main one.
async fn other_models(settings: &Settings, report: &mut Report) {
    for (name, own) in settings
        .models
        .iter()
        .filter(|(_, own)| own.has_own_server())
    {
        let provider = match auth::provider_of(name, own) {
            Ok(provider) => provider,
            Err(error) => {
                report.bad("other model", format!("{name}: {error:#}"));
                continue;
            }
        };
        let model = own.model.as_deref().unwrap_or(name);
        match timeout(TIME_LIMIT, provider.check(model)).await {
            Ok(Ok(())) => report.good("other model", format!("{name} answers")),
            Ok(Err(error)) => report.bad("other model", format!("{name}: {error}")),
            Err(_) => report.bad("other model", format!("{name} does not answer")),
        }
    }
}

/// Asks the server about the model. This uses no tokens.
async fn model(settings: &Settings, report: &mut Report) {
    let provider = match auth::provider(settings) {
        Ok(provider) => provider,
        Err(error) => return report.bad("model", format!("{error:#}")),
    };
    let model = match (&settings.model, settings.provider) {
        (Some(model), _) => model.as_str(),
        (None, settings::Api::Anthropic) => MODELS[0].id,
        (None, settings::Api::OpenAi) => {
            return report.bad(
                "model",
                "the settings name no model, which this provider needs",
            );
        }
    };
    let server = settings.base_url.as_deref();
    let server = server.map_or(String::new(), |url| format!(" at {url}"));
    match timeout(TIME_LIMIT, provider.check(model)).await {
        Ok(Ok(())) => report.good("model", format!("{model}{server} answers")),
        Ok(Err(error)) => return report.bad("model", format!("{model}{server}: {error}")),
        Err(_) => return report.bad("model", format!("{model}{server} does not answer")),
    }
    let known = provider.context_size(model).await;
    match (known, settings.context_tokens) {
        (Some(size), _) => report.good("context", format!("{size} tokens")),
        (None, Some(size)) => report.good("context", format!("{size} tokens, from the settings")),
        (None, None) => report.weak(
            "context",
            "its size is not known. Set context_tokens, so that long conversations are \
             summarized in time",
        ),
    }
}

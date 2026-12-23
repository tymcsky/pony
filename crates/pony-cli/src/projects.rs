//! `pony project`: the projects that the desktop app shows too.

use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::PathBuf,
};

use anyhow::{Context, bail};
use base64::{Engine, prelude::BASE64_STANDARD};
use clap::Subcommand;
use pony_engine::Projects;
use pony_protocol::{
    Effort, FileData, Mode,
    daemon::{Project, ProjectText},
};
use pony_store::KnownInfos;

use crate::{schedule, setup::Folders, text};

#[derive(Subcommand)]
pub enum Action {
    /// Show the projects
    List,
    /// Show the instructions and files of a project
    Show { project: String },
    /// Make a project that works in the current folder, or in the one that -C names
    New {
        name: String,
        /// What each new session of the project is told
        #[arg(long)]
        instructions: Option<String>,
        /// The model of new sessions
        #[arg(short, long)]
        model: Option<String>,
        /// How hard the model works in new sessions
        #[arg(short, long)]
        effort: Option<Effort>,
        /// The mode of new sessions
        #[arg(long)]
        mode: Option<Mode>,
        /// Give each session its own copy of the folder
        #[arg(long)]
        copy: bool,
    },
    /// Add files that all sessions of a project can read
    Add {
        project: String,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Delete a project with its files, and archive its sessions. Its folder stays
    Delete {
        project: String,
        /// Do not ask
        #[arg(long)]
        yes: bool,
    },
}

/// Returns what to show.
pub async fn run(folders: &Folders, action: Action) -> anyhow::Result<String> {
    let projects = Projects::new(&folders.home);
    let find = |name: &str| projects.named(name).map_err(anyhow::Error::msg);
    Ok(match action {
        Action::List => {
            let infos = folders.store().infos(&mut KnownInfos::default())?;
            let count = |project: &Project| {
                let own = infos
                    .iter()
                    .filter(|info| info.project.as_ref() == Some(&project.id) && !info.archived);
                own.count()
            };
            let lines: Vec<_> = projects
                .list()
                .iter()
                .map(|project| {
                    format!(
                        "{}  ({})\n  {} sessions, {} files. {}",
                        project.text.name,
                        project.id,
                        count(project),
                        project.files.len(),
                        project.text.cwd.display()
                    )
                })
                .collect();
            match lines.is_empty() {
                true => "There are no projects. `pony project new <name>` makes one.".into(),
                false => lines.join("\n"),
            }
        }
        Action::Show { project } => show(&find(&project)?),
        Action::New {
            name,
            instructions,
            model,
            effort,
            mode,
            copy,
        } => {
            let text = ProjectText {
                name,
                cwd: folders.root.clone(),
                instructions: instructions.unwrap_or_default(),
                model,
                effort,
                mode,
                copy,
            };
            let made = projects.save(None, text).map_err(anyhow::Error::msg)?;
            let (name, cwd) = (&made.text.name, made.text.cwd.display());
            let usual = projects.of_folder(&made.text.cwd);
            match usual.map_err(anyhow::Error::msg)?.id == made.id {
                true => format!("Made the project {name}. New sessions in {cwd} belong to it."),
                false => format!(
                    "Made the project {name}. The folder {cwd} has another one already, so start \
                     sessions of this one with `pony --project \"{name}\"`."
                ),
            }
        }
        Action::Add { project, files } => {
            let project = find(&project)?;
            for path in &files {
                let bytes = fs::read(path);
                let bytes = bytes.with_context(|| format!("cannot read {}", path.display()))?;
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                let file = FileData {
                    name: name.into(),
                    data: BASE64_STANDARD.encode(bytes),
                };
                let added = projects.add_file(&project.id, &file);
                added.map_err(anyhow::Error::msg)?;
            }
            show(&find(&project.id)?)
        }
        Action::Delete { project, yes } => {
            let project = find(&project)?;
            if !yes {
                if !io::stdin().is_terminal() {
                    bail!("nobody can confirm this here. Add --yes if you are sure");
                }
                print!(
                    "Delete {} with its {} files for good? The folder {} stays, and the sessions go to the archive. [y/N] ",
                    text::printable(&project.text.name),
                    project.files.len(),
                    project.text.cwd.display()
                );
                io::stdout().flush()?;
                let mut answer = String::new();
                io::stdin().read_line(&mut answer)?;
                if !matches!(answer.trim().to_lowercase().as_str(), "y" | "yes") {
                    return Ok("Nothing changed.".into());
                }
            }
            schedule::delete_project(folders, &project.id).await?;
            format!("Deleted {}.", project.text.name)
        }
    })
}

fn show(project: &Project) -> String {
    let mut shown = format!("{}\n{}\n", project.text.name, project.text.cwd.display());
    if !project.text.instructions.is_empty() {
        shown += &format!("\n{}\n", project.text.instructions);
    }
    shown += &format!("\nFiles in {}:\n", project.folder.display());
    for file in &project.files {
        shown += &format!("  {}  ({} bytes)\n", file.path, file.bytes);
    }
    if project.files.is_empty() {
        shown += "  none\n";
    }
    shown.trim_end().into()
}

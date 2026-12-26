//! Roles for agents: Markdown files in which the user describes agents of their own.
//!
//! The header has the name, a description that tells the model when to use it, and the tools it may
//! use. The text below is what an agent with this role is told. Files for Claude Code work too.

use std::{
    fs,
    path::{Path, PathBuf},
};

use pony_protocol::daemon::{AgentFile, AgentFiles, AgentText};
use pony_tools::{clip, paths};
use serde::Deserialize;
use yaml_serde::{Mapping, Value};

use crate::{
    Settings,
    skills::{read_text, split},
};

/// Where the files are, below the user's folder and below the project.
const FOLDERS: [&str; 2] = [".pony/agents", ".claude/agents"];
const MAX_DESCRIPTION_BYTES: usize = 300;
/// How much all names and descriptions may take. They are part of every request.
const MAX_LIST_BYTES: usize = 3_000;
/// Tools with which something can be changed.
const CHANGING: [&str; 4] = ["edit_file", "write_file", "rename", "shell"];

#[derive(Clone, Debug, Default)]
pub struct Role {
    pub name: String,
    pub description: String,
    pub instructions: String,
    /// The model that it wants. `None` for the one of the session.
    pub model: Option<String>,
    /// The tools that it may use. `None` for all.
    tools: Option<Vec<String>>,
    /// Tools that it may not use although it could.
    without: Vec<String>,
    file: PathBuf,
    /// Whether it came with the project.
    from_project: bool,
}

#[derive(Deserialize)]
struct Header {
    name: Option<String>,
    description: Option<String>,
    tools: Option<Names>,
    model: Option<String>,
    #[serde(rename = "disallowedTools")]
    disallowed: Option<Names>,
}

/// `Read, Grep` or a list.
#[derive(Deserialize)]
#[serde(untagged)]
enum Names {
    Text(String),
    List(Vec<String>),
}

impl Names {
    fn tools(&self) -> Vec<String> {
        let names: Vec<&str> = match self {
            Names::Text(text) => text.split(',').collect(),
            Names::List(names) => names.iter().map(String::as_str).collect(),
        };
        names.iter().flat_map(|name| tools_named(name)).collect()
    }
}

/// The tools that a name stands for. Other programs have other names for them, and can add a rule in
/// brackets, which Pony's own rules take the place of.
fn tools_named(name: &str) -> Vec<String> {
    let name = name.split('(').next().unwrap_or(name).trim();
    let known: &[&str] = match name {
        "" => &[],
        "Read" | "NotebookRead" => &["read_file"],
        "Edit" | "MultiEdit" => &["edit_file", "rename"],
        "Write" => &["write_file"],
        "Glob" | "LS" => &["glob"],
        "Grep" => &["grep"],
        "Bash" | "shell" => &["shell", "background_output", "stop_background"],
        "WebFetch" => &["web_fetch"],
        "WebSearch" => &["web_search"],
        "TodoWrite" => &["update_tasks"],
        "Skill" => &["use_skill"],
        other => &[other],
    };
    known.iter().map(|name| (*name).to_owned()).collect()
}

#[derive(Clone, Debug, Default)]
pub struct Roles {
    pub all: Vec<Role>,
    pub warnings: Vec<String>,
}

impl Roles {
    /// Finds the user's own roles in `home` (Pony's folder) and `user` (the user's folder), and the
    /// ones of the project. If two have the same name, the first one counts, so a project cannot
    /// replace one of the user.
    pub fn load(home: &Path, user: Option<&Path>, root: &Path) -> Self {
        let mut roles = Roles::default();
        roles.add_folder(&home.join("agents"), None);
        for folder in user.iter().flat_map(|user| FOLDERS.map(|f| user.join(f))) {
            roles.add_folder(&folder, None);
        }
        for folder in FOLDERS {
            roles.add_folder(&root.join(folder), Some(root));
        }
        roles
    }

    fn add_folder(&mut self, folder: &Path, within: Option<&Path>) {
        let entries = fs::read_dir(folder).into_iter().flatten().flatten();
        let mut files: Vec<_> = entries.map(|entry| entry.path()).collect();
        files.retain(|file| file.extension().is_some_and(|e| e == "md"));
        files.sort();
        for file in files {
            let Ok(real) = paths::canonical(&file) else {
                continue;
            };
            // A cloned project could link to a private file, which would then go to the model.
            let result = match within {
                Some(root) if !real.starts_with(root) => {
                    Err("it links to a file outside the project".into())
                }
                _ => read(&real, within.is_some()),
            };
            let problem = match result {
                // The user's folder can also be the project, or lie above it.
                Ok(role) if self.all.iter().any(|known| known.file == role.file) => continue,
                Ok(role) => match self.find(&role.name) {
                    None => {
                        self.all.push(role);
                        continue;
                    }
                    Some(first) => format!("{} has the same name", first.file.display()),
                },
                Err(problem) => problem,
            };
            let warning = format!("Ignored {}: {problem}.", file.display());
            self.warnings.push(warning);
        }
    }

    /// Settles which model each role gets. A project that the user does not trust cannot choose one,
    /// because that decides about the cost and about who sees the conversation.
    pub fn choose_models(&mut self, settings: &Settings, trusted: bool) {
        for role in &mut self.all {
            let wanted = role.model.take().filter(|_| trusted || !role.from_project);
            role.model = wanted.and_then(|model| settings.agent_model(&model));
        }
    }

    /// The files as they are, for an editor. `home` is Pony's folder.
    pub fn files(&self, home: &Path) -> AgentFiles {
        let own = paths::canonical(&home.join("agents")).unwrap_or_else(|_| home.join("agents"));
        let agents = self.all.iter().map(|role| AgentFile {
            editable: role.file.starts_with(&own),
            file: role.file.clone(),
            agent: AgentText {
                name: role.name.clone(),
                description: role.description.clone(),
                instructions: role.instructions.clone(),
                model: role.model.clone(),
                tools: role.tools.clone(),
            },
        });
        AgentFiles {
            agents: agents.collect(),
            warnings: self.warnings.clone(),
        }
    }

    pub fn find(&self, name: &str) -> Option<&Role> {
        self.all.iter().find(|role| role.name == name)
    }

    /// The list for the model.
    pub fn list(&self) -> String {
        let mut list = String::new();
        for role in &self.all {
            let description = clip(&role.description, MAX_DESCRIPTION_BYTES);
            let line = format!("\n- {}: {}", role.name, description.replace('\n', " "));
            // The name alone still helps if the user asks for it.
            match list.len() + line.len() <= MAX_LIST_BYTES {
                true => list.push_str(&line),
                false => list.push_str(&format!("\n- {}", role.name)),
            }
        }
        list
    }
}

impl Role {
    /// Whether it has no tool that can change anything.
    pub fn only_reads(&self) -> bool {
        !CHANGING.iter().any(|tool| self.may_use(tool))
    }

    pub fn may_use(&self, tool: &str) -> bool {
        let named = |names: &Vec<String>| names.iter().any(|name| name == tool);
        self.tools.as_ref().is_none_or(named) && !named(&self.without)
    }
}

/// Saves an agent of the user in Pony's folder `home`, in place of `old`, or as a new one.
pub fn save_agent(home: &Path, old: Option<&Path>, agent: &AgentText) -> Result<(), String> {
    let folder = home.join("agents");
    let old = old.map(|old| own_file(home, old)).transpose()?;
    let new = folder.join(format!("{}.md", agent.name));
    let file = old.clone().unwrap_or_else(|| new.clone());
    if old.is_none() && file.exists() {
        return Err(format!("There is an agent named {} already.", agent.name));
    }
    // What Pony does not know, such as a color for Claude Code, stays in the header.
    let text = old.as_ref().map(|old| read_text(old)).transpose()?;
    let header = text.as_deref().and_then(split).map(|(header, _)| header);
    let mut header: Mapping = header
        .and_then(|header| yaml_serde::from_str(header).ok())
        .unwrap_or_default();
    let mut set = |name: &str, value: Option<Value>| match value {
        Some(value) => drop(header.insert(name.into(), value)),
        None => drop(header.remove(name)),
    };
    set("name", Some(agent.name.as_str().into()));
    set("description", Some(agent.description.trim().into()));
    let model = agent.model.as_deref().filter(|model| !model.is_empty());
    set("model", model.map(Into::into));
    let tools = agent.tools.as_ref();
    set("tools", tools.map(|tools| tools.join(", ").into()));
    let header = yaml_serde::to_string(&header).map_err(|error| error.to_string())?;
    let text = format!(
        "---\n{}\n---\n{}\n",
        header.trim(),
        agent.instructions.trim()
    );
    parse(&text, &new, false)
        .map_err(|problem| format!("This agent cannot be saved: {problem}."))?;
    fs::create_dir_all(&folder)
        .and_then(|()| fs::write(&file, text))
        .map_err(|error| format!("Cannot write {}: {error}", file.display()))
}

pub fn delete_agent(home: &Path, file: &Path) -> Result<(), String> {
    let file = own_file(home, file)?;
    fs::remove_file(&file).map_err(|error| format!("Cannot delete {}: {error}", file.display()))
}

/// Makes sure that a file is one of the user's agents in Pony's folder.
fn own_file(home: &Path, file: &Path) -> Result<PathBuf, String> {
    let gone = |_| format!("There is no file {}.", file.display());
    let folder = paths::canonical(&home.join("agents")).map_err(gone)?;
    let real = paths::canonical(file).map_err(gone)?;
    let is_own = real.parent() == Some(&folder) && real.extension().is_some_and(|e| e == "md");
    is_own
        .then_some(real)
        .ok_or_else(|| "Pony only changes agents in its own folder.".into())
}

fn read(file: &Path, from_project: bool) -> Result<Role, String> {
    parse(&read_text(file)?, file, from_project)
}

fn parse(text: &str, file: &Path, from_project: bool) -> Result<Role, String> {
    let (header, body) = split(text).ok_or("it does not start with a header between --- lines")?;
    let header: Header =
        yaml_serde::from_str(header).map_err(|error| format!("its header is invalid: {error}"))?;
    let own_name = file.file_stem().unwrap_or_default().to_string_lossy();
    let name = header.name.unwrap_or_else(|| own_name.into_owned());
    let valid = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    if name.is_empty() || name.len() > 64 || !name.chars().all(valid) {
        return Err("its name may only have letters, digits and hyphens".into());
    }
    if ["explore", "work"].contains(&name.as_str()) {
        return Err("Pony has a kind of agent with this name".into());
    }
    let description = header.description.unwrap_or_default().trim().to_owned();
    if description.is_empty() {
        return Err("it has no description".into());
    }
    Ok(Role {
        name,
        description,
        instructions: body.trim().into(),
        model: header.model,
        tools: header.tools.map(|names| names.tools()),
        without: header.disallowed.map_or(Vec::new(), |names| names.tools()),
        file: file.into(),
        from_project,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_agents_of_the_user_can_be_changed() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let load = || Roles::load(home, None, &home.join("project")).files(home);
        let mut agent = AgentText {
            name: "tester".into(),
            description: "Runs tests: all of them".into(),
            instructions: "Run them.\n---\nTwice.".into(),
            model: Some("small".into()),
            tools: Some(vec!["shell".into(), "read_file".into()]),
        };
        save_agent(home, None, &agent).unwrap();
        assert!(save_agent(home, None, &agent).is_err());
        let saved = load().agents.remove(0);
        assert!(saved.editable);
        assert_eq!(saved.agent.instructions, agent.instructions);
        assert_eq!(saved.agent.description, agent.description);
        assert!(saved.agent.tools.unwrap().contains(&"read_file".to_owned()));

        let text = fs::read_to_string(&saved.file).unwrap();
        fs::write(&saved.file, text.replacen("---\n", "---\ncolor: blue\n", 1)).unwrap();
        (agent.model, agent.tools) = (None, None);
        save_agent(home, Some(&saved.file), &agent).unwrap();
        assert_eq!(load().agents[0].agent, agent);
        assert!(
            fs::read_to_string(&saved.file)
                .unwrap()
                .contains("color: blue")
        );
        agent.name = "../x".into();
        assert!(save_agent(home, None, &agent).is_err());
        let other = home.join("config.toml");
        fs::write(&other, "").unwrap();
        assert!(delete_agent(home, &other).is_err());
        delete_agent(home, &saved.file).unwrap();
        assert!(load().agents.is_empty());
    }

    #[test]
    fn roles_are_found_and_limit_the_tools() {
        let dir = tempfile::tempdir().unwrap();
        let base = paths::canonical(dir.path()).unwrap();
        let (home, root) = (base.join("home"), base.join("project"));
        let add = |folder: PathBuf, name: &str, text: &str| {
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join(name), text).unwrap();
        };
        let mine = "---\ndescription: mine\ntools: [read_file, shell]\n---\nLook well.\n";
        add(home.join("agents"), "tester.md", mine);
        let project = root.join(".claude/agents");
        let review = "---\nname: reviewer\ndescription: Reviews code\ntools: Read, Grep, \
                      mcp__docs__find\nmodel: sonnet\n---\nBe strict.";
        add(project.clone(), "a.md", review);
        add(
            project.clone(),
            "b.md",
            "---\nname: tester\ndescription: x\n---\n",
        );
        add(project.clone(), "c.md", "no header");
        add(
            project.clone(),
            "d.md",
            "---\nname: work\ndescription: x\n---\n",
        );
        add(project, "notes.txt", "x");
        let roles = Roles::load(&home, None, &root);
        assert_eq!(roles.list(), "\n- tester: mine\n- reviewer: Reviews code");
        assert_eq!(roles.warnings.len(), 3, "{:?}", roles.warnings);
        let tester = roles.find("tester").unwrap();
        assert!(!tester.only_reads() && tester.may_use("background_output"));
        assert!(!tester.may_use("edit_file"));
        let reviewer = roles.find("reviewer").unwrap();
        assert!(reviewer.only_reads() && reviewer.may_use("mcp__docs__find"));
        assert_eq!(reviewer.instructions, "Be strict.");
        assert_eq!(reviewer.model.as_deref(), Some("sonnet"));
        let chosen = |trusted| {
            let mut roles = roles.clone();
            roles.choose_models(&Settings::default(), trusted);
            roles.find("reviewer").unwrap().model.clone()
        };
        assert_eq!(chosen(true).as_deref(), Some("claude-sonnet-5-6"));
        assert_eq!(chosen(false), None);
    }
}

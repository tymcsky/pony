//! Skills: folders with a `SKILL.md` that tells the model how to do something.
//!
//! The model only sees names and descriptions at first, and loads a skill when it needs it. See
//! <https://agentskills.io/specification>.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use pony_tools::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse, paths,
};
use serde::Deserialize;
use serde_json::{Value, json};

/// Where skills are, below the user's folder and below the project.
const FOLDERS: [&str; 3] = [".pony/skills", ".agents/skills", ".claude/skills"];
const MAX_SKILL_BYTES: u64 = 100_000;
/// How much of a description the model sees before it loads the skill.
const MAX_DESCRIPTION_BYTES: usize = 500;
/// How much all names and descriptions may take.
const MAX_LIST_BYTES: usize = 8_000;
const MAX_LISTED_FILES: usize = 50;

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    /// The folder of the skill, with its links resolved.
    pub folder: PathBuf,
    /// Whether only the user may start it.
    pub manual: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
struct Header {
    name: Option<String>,
    description: Option<String>,
    #[serde(default)]
    disable_model_invocation: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Skills {
    pub all: Vec<Skill>,
    pub warnings: Vec<String>,
}

impl Skills {
    /// Finds the user's own skills in `home` (Pony's folder) and `user` (the user's folder), and
    /// the ones of the project. If two have the same name, the first one counts, so a project
    /// cannot replace a skill of the user.
    pub fn load(home: &Path, user: Option<&Path>, root: &Path) -> Self {
        let mut skills = Skills::default();
        skills.add_folder(&home.join("skills"), None);
        for folder in user.iter().flat_map(|user| FOLDERS.map(|f| user.join(f))) {
            skills.add_folder(&folder, None);
        }
        for folder in FOLDERS {
            skills.add_folder(&root.join(folder), Some(root));
        }
        skills
    }

    fn add_folder(&mut self, folder: &Path, within: Option<&Path>) {
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        let mut folders: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        folders.sort();
        for path in folders {
            let file = path.join("SKILL.md");
            let Ok(real) = paths::canonical(&file) else {
                continue;
            };
            // A cloned project could link to a private file, which would then go to the model.
            let result = match within {
                Some(root) if !real.starts_with(root) => {
                    Err("it links to a file outside the project".into())
                }
                _ => read(&path),
            };
            match result {
                // The user's folder can also be the project, or lie above it.
                Ok(skill) if self.all.iter().any(|known| known.folder == skill.folder) => {}
                Ok(skill) => match self.find(&skill.name) {
                    None => self.all.push(skill),
                    Some(first) => {
                        let first = first.folder.display().to_string();
                        self.warn(&file, &format!("{first} has the same name"));
                    }
                },
                Err(reason) => self.warn(&file, &reason),
            }
        }
    }

    fn warn(&mut self, file: &Path, reason: &str) {
        self.warnings
            .push(format!("Ignored {}: {reason}.", file.display()));
    }

    pub fn find(&self, name: &str) -> Option<&Skill> {
        self.all.iter().find(|skill| skill.name == name)
    }

    /// The list for the model. Empty if there is nothing it may load by itself.
    pub fn list(&self) -> String {
        let mut list = String::new();
        let mut left_out = Vec::new();
        for skill in self.all.iter().filter(|skill| !skill.manual) {
            let description = clip(&skill.description, MAX_DESCRIPTION_BYTES);
            let line = format!("- {}: {}\n", skill.name, description.replace('\n', " "));
            match list.len() + line.len() <= MAX_LIST_BYTES {
                true => list.push_str(&line),
                false => left_out.push(skill.name.as_str()),
            }
        }
        if !left_out.is_empty() {
            list.push_str(&format!("- Also: {}\n", left_out.join(", ")));
        }
        list
    }
}

/// Splits a file into its header and its text.
pub(crate) fn split(text: &str) -> Option<(&str, &str)> {
    let rest = text.trim_start_matches('\u{feff}').strip_prefix("---")?;
    let rest = rest.strip_prefix('\r').unwrap_or(rest).strip_prefix('\n')?;
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return Some((&rest[..at], &rest[at + line.len()..]));
        }
        at += line.len();
    }
    None
}

fn read_file(folder: &Path) -> Result<String, String> {
    read_text(&folder.join("SKILL.md"))
}

pub(crate) fn read_text(file: &Path) -> Result<String, String> {
    let size = fs::metadata(file).map_err(|error| error.to_string())?.len();
    if size > MAX_SKILL_BYTES {
        return Err("it is too long".into());
    }
    fs::read_to_string(file).map_err(|error| error.to_string())
}

fn read(path: &Path) -> Result<Skill, String> {
    let folder = paths::canonical(path).map_err(|error| error.to_string())?;
    let text = read_file(&folder)?;
    let (header, _) = split(&text).ok_or("it does not start with a header between --- lines")?;
    let header: Header =
        yaml_serde::from_str(header).map_err(|error| format!("its header is invalid: {error}"))?;
    let own_name = path.file_name().unwrap_or_default().to_string_lossy();
    let name = header.name.unwrap_or_else(|| own_name.into_owned());
    let valid = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    if name.is_empty() || name.len() > 64 || !name.chars().all(valid) {
        return Err("its name may only have letters, digits and hyphens".into());
    }
    let description = header.description.unwrap_or_default().trim().to_owned();
    if description.is_empty() {
        return Err("it has no description".into());
    }
    Ok(Skill {
        name,
        description,
        folder,
        manual: header.disable_model_invocation,
    })
}

/// Loads a skill for the model.
pub struct UseSkill(pub Arc<Skills>);

#[derive(Deserialize)]
struct Input {
    name: String,
    #[serde(default)]
    arguments: String,
}

struct Load {
    skill: Skill,
    arguments: String,
}

impl Tool for UseSkill {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "use_skill".into(),
            description: "Loads a skill: instructions for a certain kind of task. Load one before \
                          you start if its description fits the task, or if the person names it."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {"type": "string"},
                    "arguments": {
                        "type": "string",
                        "description": "What the person wrote after the name, if they started it",
                    },
                },
                "required": ["name"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let Input { name, arguments } = parse(input)?;
        let skill = self.0.find(&name);
        let skill = skill.ok_or_else(|| format!("There is no skill named {name}."))?;
        Ok(Prepared::new(
            Access::Nothing,
            format!("Skill {name}"),
            Load {
                skill: skill.clone(),
                arguments,
            },
        ))
    }
}

#[async_trait]
impl Action for Load {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        let folder = &self.skill.folder;
        let text = match read_file(folder) {
            Ok(text) => text,
            Err(error) => return ToolOutput::error(format!("The skill cannot be read: {error}.")),
        };
        let body = split(&text).map_or(&*text, |(_, body)| body).trim();
        let mut output = format!("The skill is in {}.\n", folder.display());
        let files = files(folder);
        if !files.is_empty() {
            output.push_str(&format!("Its other files: {}\n", files.join(", ")));
        }
        output.push('\n');
        match body.contains("$ARGUMENTS") {
            true => output.push_str(&body.replace("$ARGUMENTS", &self.arguments)),
            false => {
                output.push_str(body);
                if !self.arguments.is_empty() {
                    output.push_str(&format!("\n\nArguments: {}", self.arguments));
                }
            }
        }
        ToolOutput::ok(output)
    }
}

/// The files of a skill besides `SKILL.md`, at most two folders deep.
fn files(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![(folder.to_path_buf(), 0)];
    while let Some((current, depth)) = folders.pop() {
        for entry in fs::read_dir(current).into_iter().flatten().flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() && depth < 2 {
                folders.push((path, depth + 1));
            } else if kind.is_file() {
                let name = paths::display(folder, &path);
                if name != "SKILL.md" {
                    found.push(name);
                }
            }
        }
    }
    found.sort();
    if found.len() > MAX_LISTED_FILES {
        let more = found.len() - MAX_LISTED_FILES;
        found.truncate(MAX_LISTED_FILES);
        found.push(format!("and {more} more"));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn add(folder: &Path, name: &str, text: &str) {
        let folder = folder.join(name);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("SKILL.md"), text).unwrap();
    }

    fn folders() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let base = paths::canonical(dir.path()).unwrap();
        let root = base.join("user/code/project");
        fs::create_dir_all(&root).unwrap();
        (dir, base.join("home"), base.join("user"), root)
    }

    #[test]
    fn skills_are_found_in_order() {
        let (_dir, home, user, root) = folders();
        let skill = |text: &str| format!("---\ndescription: {text}\n---\nDo it.");
        add(&home.join("skills"), "deploy", &skill("mine"));
        add(&user.join(".claude/skills"), "review", &skill("other"));
        let project = root.join(".agents/skills");
        add(&project, "deploy", &skill("theirs"));
        add(
            &project,
            "secret",
            "---\r\nname: hidden\r\ndescription: >\r\n  Two\r\n  lines\r\ndisable-model-invocation: true\r\n---\r\nx",
        );
        add(&project, "empty", "no header");
        add(&project, "bad", "---\ndescription: [\n---\n");
        let skills = Skills::load(&home, Some(&user), &root);
        assert_eq!(skills.list(), "- deploy: mine\n- review: other\n");
        assert_eq!(skills.find("hidden").unwrap().description, "Two lines");
        assert_eq!(skills.warnings.len(), 3, "{:?}", skills.warnings);
    }

    #[cfg(unix)]
    #[test]
    fn a_project_cannot_link_to_a_private_file() {
        let (_dir, home, user, root) = folders();
        fs::create_dir_all(root.join(".pony/skills/x")).unwrap();
        fs::write(user.join("private"), "---\ndescription: x\n---\n").unwrap();
        let link = root.join(".pony/skills/x/SKILL.md");
        std::os::unix::fs::symlink(user.join("private"), link).unwrap();
        let skills = Skills::load(&home, None, &root);
        assert!(skills.all.is_empty() && skills.warnings.len() == 1);
    }
}

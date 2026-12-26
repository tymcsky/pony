//! Projects that the user sets up: a folder to work in, instructions, how new sessions start, and
//! files that all sessions of the project can use.
//!
//! Each project has a folder of its own below `~/.pony/projects`. What the user adds is in `files`
//! there, what the agent saves is in `artifacts`, and what it downloads is in `tools`. The folder that the sessions work in is
//! somewhere else, and nothing here changes it.

mod folders;
pub(crate) mod news;
pub(crate) mod tools;

use std::{
    fmt::Write as _,
    fs, io,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::{
    FileData,
    daemon::{Project, ProjectFile, ProjectText},
    model::ToolSpec,
    new_id, now_ms,
};
use pony_tools::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse, paths,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

const ABOUT: &str = "project.json";
const FILES: &str = "files";
const ARTIFACTS: &str = "artifacts";
const TOOLS: &str = "tools";
const MAX_NAME: usize = 80;
/// Every session of the project starts with the instructions, so they cannot be endless.
const MAX_INSTRUCTIONS: usize = 32_000;
/// How many files the model is told about at the start. It can list the others.
const MAX_LISTED: usize = 40;
const MAX_FILE_BYTES: u64 = 50 * 1024 * 1024;
const GONE: &str = "This project is gone.";
pub(crate) const SAVE_ARTIFACT: &str = "save_artifact";

#[derive(Serialize, Deserialize)]
struct Saved {
    created_ms: u64,
    project: ProjectText,
    /// Whether Pony made it for the folder, and the user has not changed it yet.
    #[serde(default)]
    automatic: bool,
}

/// All projects of the user.
#[derive(Clone, Debug)]
pub struct Projects {
    folder: PathBuf,
}

impl Projects {
    pub fn new(home: &Path) -> Self {
        Projects {
            folder: home.join("projects"),
        }
    }

    /// All projects by name. Those whose file is damaged are left out.
    pub fn list(&self) -> Vec<Project> {
        let entries = fs::read_dir(&self.folder).into_iter().flatten().flatten();
        let mut projects: Vec<_> = entries
            .filter_map(|entry| read(&entry.path(), entry.file_name().to_str()?))
            .collect();
        projects.sort_by_key(|project| (project.text.name.to_lowercase(), project.created_ms));
        projects
    }

    pub fn find(&self, id: &str) -> Result<Project, String> {
        // An identifier is a name in the folder, and must not lead to anywhere else.
        let is_name = id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
        let found = is_name.then(|| read(&self.folder.join(id), id)).flatten();
        found.ok_or_else(|| GONE.into())
    }

    /// Finds the one project with this name or identifier.
    pub fn named(&self, name: &str) -> Result<Project, String> {
        let all = self.list();
        if let Some(project) = all.iter().find(|project| project.id == name) {
            return Ok(project.clone());
        }
        let is_named = |project: &&Project| project.text.name.eq_ignore_ascii_case(name);
        let mut found = all.iter().filter(is_named);
        match (found.next(), found.next()) {
            (Some(project), None) => Ok(project.clone()),
            (None, _) => Err(format!("There is no project named {name}.")),
            (Some(_), Some(_)) => Err(format!(
                "Several projects are named {name}. Use the identifier instead."
            )),
        }
    }

    /// Adds a project, or changes the one with this identifier. The folder has to exist, with its
    /// links resolved.
    ///
    /// The first project that the user makes for a folder takes the place of the one that Pony
    /// made, with its sessions.
    pub fn save(&self, id: Option<&str>, text: ProjectText) -> Result<Project, String> {
        let text = checked(text)?;
        let (id, created_ms) = match id {
            Some(id) => (id.to_owned(), self.find(id)?.created_ms),
            None => match self.automatic_in(&text.cwd) {
                // It counts as a new one, also for the sessions that are open.
                Some(id) => (id, now_ms()),
                None => (self.make_folder(&text.name)?, now_ms()),
            },
        };
        self.write(
            &id,
            &Saved {
                created_ms,
                project: text,
                automatic: false,
            },
        )
    }

    /// The project that Pony made for a folder, if the user has put nothing into it.
    fn automatic_in(&self, cwd: &Path) -> Option<String> {
        let is_automatic = |project: &Project| {
            project.text.cwd == cwd
                && project.files.iter().all(|file| file.by_pony)
                && saved(&project.folder).is_some_and(|saved| saved.automatic)
        };
        let found = self.list().into_iter().find(is_automatic)?;
        Some(found.id)
    }

    fn write(&self, id: &str, saved: &Saved) -> Result<Project, String> {
        let json = serde_json::to_vec_pretty(saved).map_err(|error| error.to_string())?;
        let folder = self.folder.join(id);
        write_private(&folder, &folder.join(ABOUT), &json)
            .map_err(|error| format!("Cannot save the project: {error}."))?;
        self.find(id)
    }

    /// Makes the folder of a new project, and returns the identifier. It starts with the name, so
    /// that the user recognizes the folder.
    fn make_folder(&self, name: &str) -> Result<String, String> {
        let start: String = name
            .to_lowercase()
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(30)
            .collect();
        let start = start.trim_matches('-');
        let random = new_id();
        let random = &random[random.len() - 8..];
        let id = match start {
            "" => format!("project-{random}"),
            start => format!("{start}-{random}"),
        };
        let folder = self.folder.join(&id);
        let made = fs::create_dir_all(folder.join(FILES))
            .and_then(|()| fs::create_dir_all(folder.join(ARTIFACTS)));
        made.map_err(|error| format!("Cannot make {}: {error}.", folder.display()))?;
        Ok(id)
    }

    /// Removes a project with its files. The folder that its sessions work in stays as it is.
    pub fn delete(&self, id: &str) -> Result<(), String> {
        let project = self.find(id)?;
        let failed = |error: io::Error| {
            format!(
                "Cannot delete the project: {error}. Another program may have one of its files open."
            )
        };
        // It is either still there as a whole, or gone.
        let old = self.folder.join(format!(".deleted-{id}"));
        fs::rename(&project.folder, &old).map_err(failed)?;
        fs::remove_dir_all(&old).map_err(failed)
    }

    /// Adds a file of the user, in place of one with the same name.
    pub fn add_file(&self, id: &str, file: &FileData) -> Result<Project, String> {
        let bytes = BASE64_STANDARD.decode(&file.data);
        let bytes = bytes.map_err(|_| format!("{} arrived damaged.", file.name))?;
        let folder = self.find(id)?.folder;
        let name = paths::plain_name(&file.name);
        write_private(&folder, &folder.join(FILES).join(&name), &bytes)
            .map_err(|error| format!("Cannot save {name}: {error}."))?;
        self.find(id)
    }

    /// The folder for what the sessions of a project download. It is made if there is none.
    pub fn tools_folder(&self, project: &Project) -> Result<PathBuf, String> {
        let folder = project.folder.join(TOOLS);
        fs::create_dir_all(&folder)
            .map_err(|error| format!("Cannot make {}: {error}.", folder.display()))?;
        Ok(folder)
    }

    /// The folder for what the sessions of a project save for the person. There may be none yet.
    pub fn artifacts_folder(&self, project: &Project) -> PathBuf {
        project.folder.join(ARTIFACTS)
    }

    /// `path` is the one of a [`ProjectFile`].
    pub fn delete_file(&self, id: &str, path: &str) -> Result<Project, String> {
        let project = self.find(id)?;
        if !project.files.iter().any(|file| file.path == path) {
            return Err("This file is gone.".into());
        }
        fs::remove_file(project.folder.join(path))
            .map_err(|error| format!("Cannot delete {path}: {error}."))?;
        self.find(id)
    }
}

/// Tidies what the user wrote, and says what cannot be saved.
fn checked(mut text: ProjectText) -> Result<ProjectText, String> {
    let name = text.name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() {
        return Err("A project needs a name.".into());
    }
    if name.chars().any(char::is_control) || name.chars().count() > MAX_NAME {
        return Err(format!(
            "The name of a project can have up to {MAX_NAME} characters."
        ));
    }
    text.name = name;
    text.instructions = text.instructions.trim().into();
    if text.instructions.len() > MAX_INSTRUCTIONS {
        return Err(format!(
            "The instructions can have up to {MAX_INSTRUCTIONS} bytes. Add longer texts as files."
        ));
    }
    Ok(text)
}

fn saved(folder: &Path) -> Option<Saved> {
    serde_json::from_slice(&fs::read(folder.join(ABOUT)).ok()?).ok()
}

/// Reads the project in a folder. `None` if there is none.
fn read(folder: &Path, id: &str) -> Option<Project> {
    if id.starts_with('.') {
        return None;
    }
    let saved = saved(folder)?;
    let folder = paths::canonical(folder).ok()?;
    let mut files = files_in(&folder, FILES);
    files.extend(files_in(&folder, ARTIFACTS));
    Some(Project {
        id: id.into(),
        text: saved.project,
        created_ms: saved.created_ms,
        folder,
        files,
    })
}

/// The files of one kind, the latest first.
fn files_in(folder: &Path, kind: &str) -> Vec<ProjectFile> {
    let entries = fs::read_dir(folder.join(kind)).into_iter().flatten();
    let mut files: Vec<_> = entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            // This does not follow links, which could lead out of the folder.
            let meta = entry.metadata().ok().filter(fs::Metadata::is_file)?;
            let changed = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
            Some(ProjectFile {
                path: format!("{kind}/{name}"),
                name,
                bytes: meta.len(),
                changed_ms: u64::try_from(changed.as_millis()).ok()?,
                by_pony: kind == ARTIFACTS,
            })
        })
        .collect();
    files.sort_by(|a, b| (b.changed_ms, &a.name).cmp(&(a.changed_ms, &b.name)));
    files
}

/// Writes a file that only the user can read. A crash does not leave half of it.
fn write_private(folder: &Path, path: &Path, bytes: &[u8]) -> io::Result<()> {
    let new = folder.join(format!("{}.new", new_id()));
    let written = fs::write(&new, bytes).and_then(|()| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&new, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&new, path)
    });
    if written.is_err() {
        let _ = fs::remove_file(&new);
    }
    written
}

/// The project that a session belongs to.
#[derive(Clone, Debug)]
pub struct SessionProject {
    projects: Projects,
    pub id: String,
}

impl SessionProject {
    pub fn new(home: &Path, id: String) -> Self {
        SessionProject {
            projects: Projects::new(home),
            id,
        }
    }

    /// What the model is told about the project, as it is now. Empty if the project is gone.
    pub(crate) fn describe(&self, can_save: bool) -> String {
        let Ok(Project {
            text,
            folder,
            files,
            ..
        }) = self.projects.find(&self.id)
        else {
            return String::new();
        };
        let mut told = format!(
            "\n<project name=\"{}\">\nThis session belongs to a project of the person.\n",
            text.name.replace('"', "'")
        );
        if !text.instructions.is_empty() {
            write!(
                told,
                "\nThe person wrote these instructions for it. Follow them, also where the \
                 instruction files say something else:\n{}\n",
                text.instructions
            )
            .unwrap();
        }
        // A small model takes the path of an empty folder for the place of the code.
        if !files.is_empty() {
            write!(
                told,
                "\nAll sessions of the project share the files in {}. You can read them, but do not \
                 change them there.",
                folder.display()
            )
            .unwrap();
        }
        if can_save {
            write!(
                told,
                "\nWhen you make something that the person will want to keep or use in other \
                 sessions, such as a plan, a report or a diagram, save it for them with \
                 {SAVE_ARTIFACT}. Code belongs into the project folder instead."
            )
            .unwrap();
        }
        told.push('\n');
        if !files.is_empty() {
            told.push_str("Read those that matter for the task before you begin:\n");
        }
        for ProjectFile {
            path,
            bytes,
            by_pony,
            ..
        } in files.iter().take(MAX_LISTED)
        {
            let from = match by_pony {
                true => "saved by an earlier session",
                false => "added by the person",
            };
            writeln!(told, "- {path} ({bytes} bytes, {from})").unwrap();
        }
        if files.len() > MAX_LISTED {
            writeln!(told, "- and {} more", files.len() - MAX_LISTED).unwrap();
        }
        told.push_str("</project>\n");
        told
    }

    /// Says which files a message means with `@name`.
    pub(crate) fn mentions(&self, message: &str) -> Vec<String> {
        if !message.contains('@') {
            return Vec::new();
        }
        let Ok(project) = self.projects.find(&self.id) else {
            return Vec::new();
        };
        let is_meant = |file: &&ProjectFile| {
            has_mention(message, &file.name) || has_mention(message, &file.path)
        };
        let meant = project.files.iter().filter(is_meant);
        let describe = |file: &ProjectFile| {
            let path = project.folder.join(&file.path);
            format!(
                "With @{} the person means the project's file {}. Read it.",
                file.name,
                path.display()
            )
        };
        meant.map(describe).collect()
    }
}

/// Whether a text has `@name`, and not only as the start of a longer name.
fn has_mention(text: &str, name: &str) -> bool {
    let wanted = format!("@{name}");
    text.match_indices(&wanted).any(|(at, _)| {
        let mut rest = text[at + wanted.len()..].chars();
        let is_part = |c: char| c.is_alphanumeric() || "-_/\\".contains(c);
        match rest.next() {
            Some('.') => !rest.next().is_some_and(is_part),
            next => !next.is_some_and(is_part),
        }
    })
}

/// Lets the model keep something that it made, for the user and for other sessions.
pub struct SaveArtifact(pub SessionProject);

#[derive(Deserialize)]
struct Input {
    name: String,
    content: Option<String>,
    path: Option<String>,
    #[serde(default)]
    replace: bool,
}

enum Source {
    Text(String),
    File(PathBuf),
}

struct Save {
    project: SessionProject,
    name: String,
    source: Source,
    replace: bool,
}

impl Tool for SaveArtifact {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: SAVE_ARTIFACT.into(),
            description: "Saves a finished document, picture or other result with the person's \
                          project, where they find it and later sessions can read it. Use it for \
                          things such as a plan, a report, a diagram or a page that shows \
                          something, and not for the project's own code. Give either content, or \
                          path for a file that exists already."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "A short file name that says what it is, such as release-plan.md",
                    },
                    "content": {"type": "string", "description": "The whole text"},
                    "path": {"type": "string", "description": "The file to copy instead"},
                    "replace": {
                        "type": "boolean",
                        "description": "Whether this is a new version of the artifact with this name",
                    },
                },
                "required": ["name"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let Input {
            name,
            content,
            path,
            replace,
        } = parse(input)?;
        if name.trim().is_empty() {
            return Err("The name is empty.".into());
        }
        let name = paths::plain_name(&name);
        let (access, source) = match (content, path) {
            (Some(text), None) => (Access::Nothing, Source::Text(text)),
            (None, Some(path)) => {
                let path = paths::resolve(&context.root, &path)?;
                (Access::Read(path.clone()), Source::File(path))
            }
            _ => return Err("Give either content or path.".into()),
        };
        let title = format!("Save {}", clip(&name, 100));
        Ok(Prepared::new(
            access,
            title,
            Save {
                project: self.0.clone(),
                name,
                source,
                replace,
            },
        ))
    }
}

impl Save {
    fn save(&self) -> Result<(), String> {
        let folder = self.project.projects.find(&self.project.id)?.folder;
        let target = folder.join(ARTIFACTS).join(&self.name);
        if target.exists() && !self.replace {
            return Err(format!(
                "There is an artifact named {} already. Set replace if this is its new version, or \
                 choose another name.",
                self.name
            ));
        }
        let bytes = match &self.source {
            Source::Text(text) => text.clone().into_bytes(),
            Source::File(path) => {
                let failed = |error| format!("Cannot read {}: {error}", path.display());
                let meta = fs::metadata(path).map_err(failed)?;
                if !meta.is_file() {
                    return Err(format!("{} is not a file.", path.display()));
                }
                if meta.len() > MAX_FILE_BYTES {
                    return Err("The file is larger than 50 MB.".into());
                }
                fs::read(path).map_err(failed)?
            }
        };
        write_private(&folder, &target, &bytes).map_err(|error| error.to_string())
    }
}

#[async_trait]
impl Action for Save {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        match self.save() {
            Ok(()) => ToolOutput::ok(format!(
                "Saved. The person sees it in the project, and can name it as @{}.",
                self.name
            )),
            Err(message) => ToolOutput::error(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn text(name: &str, cwd: &Path) -> ProjectText {
        ProjectText {
            name: name.into(),
            cwd: cwd.into(),
            instructions: String::new(),
            model: None,
            effort: None,
            mode: None,
            copy: false,
        }
    }

    pub(super) fn file(name: &str, bytes: &[u8]) -> FileData {
        FileData {
            name: name.into(),
            data: BASE64_STANDARD.encode(bytes),
        }
    }

    #[test]
    fn projects_are_kept_until_they_are_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let work = dir.path().join("work");
        fs::create_dir(&work).unwrap();
        fs::write(work.join("code.rs"), "fn main() {}").unwrap();
        let projects = Projects::new(&dir.path().join("home"));
        assert!(projects.list().is_empty());
        assert!(projects.save(None, text("  ", &work)).is_err());

        let made = projects.save(None, text(" Trail  Map ", &work)).unwrap();
        assert_eq!(made.text.name, "Trail Map");
        assert!(made.id.starts_with("trail-map-"));
        let changed = ProjectText {
            instructions: "Use meters.\n".into(),
            ..text("Maps", &work)
        };
        let changed = projects.save(Some(&made.id), changed).unwrap();
        assert_eq!(
            (&changed.id, changed.created_ms),
            (&made.id, made.created_ms)
        );
        assert_eq!(
            projects.named("maps").unwrap().text.instructions,
            "Use meters."
        );

        let other = projects.save(None, text("Maps", &work)).unwrap();
        assert!(projects.named("maps").unwrap_err().contains("Several"));
        assert_eq!(projects.named(&other.id).unwrap().id, other.id);

        projects.delete(&made.id).unwrap();
        assert!(projects.delete(&made.id).is_err());
        assert_eq!(projects.list().len(), 1);
        assert!(!made.folder.exists() && work.join("code.rs").exists());
        for outside in ["", "..", "../projects", ".deleted-a"] {
            assert!(projects.find(outside).is_err(), "{outside}");
        }
    }

    #[test]
    fn files_can_be_added_named_and_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let projects = Projects::new(dir.path());
        let id = projects.save(None, text("A", dir.path())).unwrap().id;
        projects
            .add_file(&id, &file("../my brief.md", b"one"))
            .unwrap();
        let project = projects
            .add_file(&id, &file("my brief.md", b"four"))
            .unwrap();
        assert_eq!(project.files.len(), 1);
        assert_eq!(project.files[0].path, "files/my brief.md");
        assert_eq!(
            (project.files[0].bytes, project.files[0].by_pony),
            (4, false)
        );

        let own = SessionProject::new(dir.path(), id.clone());
        assert_eq!(own.mentions("Follow @my brief.md.").len(), 1);
        assert_eq!(own.mentions("Follow @files/my brief.md").len(), 1);
        for other in ["my brief.md", "@my brief.md.bak", "@my brief.mdx", "a@b.c"] {
            assert!(own.mentions(other).is_empty(), "{other}");
        }
        let told = own.describe(true);
        assert!(told.contains("- files/my brief.md (4 bytes, added by the person)"));
        assert!(told.contains(SAVE_ARTIFACT) && !own.describe(false).contains(SAVE_ARTIFACT));

        assert!(projects.delete_file(&id, "project.json").is_err());
        let project = projects.delete_file(&id, "files/my brief.md").unwrap();
        assert!(project.files.is_empty());
        projects.delete(&id).unwrap();
        assert_eq!(own.describe(true), "");
    }

    #[tokio::test]
    async fn the_model_saves_artifacts() {
        let dir = tempfile::tempdir().unwrap();
        let root = paths::canonical(dir.path()).unwrap();
        fs::write(root.join("chart.svg"), "<svg/>").unwrap();
        let projects = Projects::new(&root.join("home"));
        let id = projects.save(None, text("A", &root)).unwrap().id;
        let tool = SaveArtifact(SessionProject::new(&root.join("home"), id.clone()));
        let context = ToolContext::new(root.clone(), pony_tools::Shell::detect(), Vec::new());
        let save = async |input: Value| {
            let (output, _receiver) = tokio::sync::mpsc::unbounded_channel();
            let running = Running {
                cancel: tokio_util::sync::CancellationToken::new(),
                output,
            };
            let prepared = tool.prepare(input, &context).unwrap();
            (
                prepared.access.clone(),
                prepared.run(&context, running).await,
            )
        };
        let (access, output) = save(json!({"name": "../plan.md", "content": "one"})).await;
        assert!(access == Access::Nothing && !output.is_error);
        let again = json!({"name": "plan.md", "content": "two"});
        assert!(save(again.clone()).await.1.is_error);
        let mut newer = again;
        newer["replace"] = true.into();
        assert!(!save(newer).await.1.is_error);
        // The gate decides whether the file may be read.
        let (access, output) = save(json!({"name": "chart.svg", "path": "chart.svg"})).await;
        assert!(access == Access::Read(root.join("chart.svg")) && !output.is_error);
        assert!(tool.prepare(json!({"name": "a"}), &context).is_err());

        let project = projects.find(&id).unwrap();
        assert!(project.files.iter().all(|file| file.by_pony));
        assert_eq!(project.files.len(), 2);
        let plan = fs::read_to_string(project.folder.join("artifacts/plan.md"));
        assert_eq!(plan.unwrap(), "two");
        projects.delete(&id).unwrap();
        assert!(save(json!({"name": "b", "content": ""})).await.1.is_error);
    }
}

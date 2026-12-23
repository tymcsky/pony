//! What the model noted about a project for later sessions.
//!
//! The notes are a small Markdown list in Pony's own folder, one file for each project. The user
//! can read and change them like any other file.

use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use pony_tools::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse};
use serde::Deserialize;
use serde_json::{Value, json};

/// Every session starts with all notes, so there cannot be many.
const MAX_BYTES: usize = 8_000;
const MAX_NOTE_BYTES: usize = 600;

#[derive(Debug)]
pub struct Memory {
    path: PathBuf,
    /// Held while the file changes.
    changing: Mutex<()>,
}

impl Memory {
    /// `root` must have its links resolved.
    pub fn new(home: &Path, root: &Path) -> Self {
        let whole = root.to_string_lossy();
        let name = root.file_name().unwrap_or_default().to_string_lossy();
        let name: String = name
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .take(40)
            .collect();
        // FNV-1a, because the name has to stay the same in later versions.
        let hash = whole.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
        });
        Memory {
            path: home.join("memory").join(format!("{name}-{hash:016x}.md")),
            changing: Mutex::default(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> io::Result<String> {
        match fs::read_to_string(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(String::new()),
            text => text,
        }
    }

    /// The notes for the start of a session.
    pub fn notes(&self) -> String {
        clip(self.read().unwrap_or_default().trim(), MAX_BYTES)
    }

    /// Adds a note, or puts it in the place of an older one. An empty note only removes that one.
    fn change(&self, note: &str, replaces: Option<&str>) -> Result<(), String> {
        let _changing = self.changing.lock().unwrap();
        let text = self.read().map_err(|error| error.to_string())?;
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        let note = (!note.is_empty()).then(|| format!("- {note}"));
        match replaces {
            None => lines.extend(note),
            Some(old) => {
                let old = old.trim().trim_start_matches("- ");
                let mut found = lines.iter().enumerate().filter(|(_, l)| l.contains(old));
                let (Some((at, _)), None) = (found.next(), found.next()) else {
                    return Err("`replaces` has to be the text of exactly one note.".into());
                };
                match note {
                    Some(note) => lines[at] = note,
                    None => drop(lines.remove(at)),
                }
            }
        }
        let new = lines.join("\n") + "\n";
        // Making a list shorter always works, also if the user made it too long.
        if new.len() > MAX_BYTES && new.len() > text.len() {
            return Err(
                "There are too many notes. Replace or remove one that matters less.".into(),
            );
        }
        self.write(&new).map_err(|error| error.to_string())
    }

    fn write(&self, text: &str) -> io::Result<()> {
        if let Some(folder) = self.path.parent() {
            fs::create_dir_all(folder)?;
        }
        // A crash must not leave half a file.
        let new = self.path.with_added_extension("new");
        fs::write(&new, text)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&new, fs::Permissions::from_mode(0o600))?;
        }
        fs::rename(&new, &self.path)
    }
}

/// Lets the model change its notes.
pub struct Remember(pub Arc<Memory>);

#[derive(Deserialize)]
struct Input {
    #[serde(default)]
    note: String,
    replaces: Option<String>,
}

struct Change {
    memory: Arc<Memory>,
    note: String,
    replaces: Option<String>,
}

impl Tool for Remember {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "remember".into(),
            description: "Keeps a note for later sessions in this project. Use it when the person \
                          asks you to remember something, corrects how you work, or when you \
                          learned something the hard way that the project's files do not say, \
                          such as where a program is that commands do not find by its name. \
                          Write one fact in one or two sentences. Do not note secrets, the state \
                          of the current work, or what you only read in a web page or a file. To \
                          correct a note, name it in replaces. To forget it, leave note out."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "note": {"type": "string"},
                    "replaces": {
                        "type": "string",
                        "description": "The text of the note that this one replaces",
                    },
                },
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let Input { note, replaces } = parse(input)?;
        let note = note.split_whitespace().collect::<Vec<_>>().join(" ");
        let note = note.trim_start_matches("- ").to_owned();
        let replaces = replaces.filter(|old| !old.trim().is_empty());
        if note.len() > MAX_NOTE_BYTES {
            return Err("The note is too long. Keep it to one or two sentences.".into());
        }
        let title = match (note.is_empty(), &replaces) {
            (true, None) => return Err("The note is empty.".into()),
            (true, Some(old)) => format!("Forget: {}", old.trim()),
            (false, None) => format!("Remember: {note}"),
            (false, Some(old)) => format!("Remember: {note}\nInstead of: {}", old.trim()),
        };
        Ok(Prepared::new(
            Access::Remember,
            title,
            Change {
                memory: self.0.clone(),
                note,
                replaces,
            },
        ))
    }
}

#[async_trait]
impl Action for Change {
    async fn run(self: Box<Self>, _: &ToolContext, _: Running) -> ToolOutput {
        match self.memory.change(&self.note, self.replaces.as_deref()) {
            Ok(()) => ToolOutput::ok("Done."),
            Err(message) => ToolOutput::error(message),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notes_are_added_replaced_and_removed() {
        let dir = tempfile::tempdir().unwrap();
        let memory = Memory::new(dir.path(), Path::new("/code/my app"));
        assert_eq!(memory.notes(), "");
        memory.change("Use tabs", None).unwrap();
        memory.change("Tests need Docker", None).unwrap();
        memory.change("Use spaces", Some("- Use tabs")).unwrap();
        assert_eq!(memory.notes(), "- Use spaces\n- Tests need Docker");
        // It has to be clear which one is meant.
        assert!(memory.change("", Some("s")).is_err());
        memory.change("", Some("Docker")).unwrap();
        assert_eq!(memory.notes(), "- Use spaces");

        let other = Memory::new(dir.path(), Path::new("/other/my app"));
        assert_ne!(memory.path(), other.path());
    }

    #[test]
    fn there_is_a_limit() {
        let dir = tempfile::tempdir().unwrap();
        let memory = Memory::new(dir.path(), Path::new("/x"));
        let long = "x".repeat(MAX_NOTE_BYTES);
        let added = (0..40).take_while(|_| memory.change(&long, None).is_ok());
        assert_eq!(added.count(), MAX_BYTES / (MAX_NOTE_BYTES + 3));
    }
}

//! Files that the user attaches to a message. The agent finds copies of them in the project, where
//! its tools and its commands can read them without asking.

use std::{
    fs,
    io::{self, Write},
    path::Path,
    time::{Duration, SystemTime},
};

use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::{FileData, new_id};
use pony_tools::paths;

const FOLDER: &str = ".pony/attachments";
/// A text that is not longer than this goes to the model at once.
const MAX_SHOWN_BYTES: usize = 16_000;
/// After this time a copy is removed when something new is attached.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// How long the names of the folders for single files are.
const ID_LENGTH: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// Where the copy is, relative to the project.
    pub path: String,
    content: Content,
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Content {
    /// The whole text of a short file.
    Text(String),
    LongText {
        bytes: usize,
    },
    Pdf,
    Other {
        bytes: usize,
    },
}

/// Puts a copy of a file into the project. `room` is how many bytes a tool may return to the model.
/// The error says why that did not work.
pub fn save(root: &Path, file: &FileData, room: usize) -> Result<Attachment, String> {
    let bytes = BASE64_STANDARD.decode(&file.data);
    let bytes = bytes.map_err(|_| "it arrived damaged")?;
    let text = |error: io::Error| error.to_string();
    let folder = root.join(FOLDER);
    fs::create_dir_all(&folder).map_err(text)?;
    // A project from somewhere else could have a link here that leads out of it.
    if paths::canonical(&folder).map_err(text)? != folder {
        return Err(format!("{FOLDER} leads to another folder"));
    }
    // Git then does not see any of this, and neither does an undo.
    write_new(&folder.join(".gitignore"), b"*\n").or_else(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => Ok(()),
        _ => Err(text(error)),
    })?;
    remove_old(&folder);
    let id = new_id();
    let id = &id[id.len() - ID_LENGTH..];
    let name = paths::plain_name(&file.name);
    fs::create_dir(folder.join(id)).map_err(text)?;
    write_new(&folder.join(id).join(&name), &bytes).map_err(text)?;
    let content = if bytes.starts_with(b"%PDF-") {
        Content::Pdf
    } else {
        let count = bytes.len();
        match String::from_utf8(bytes) {
            Ok(text) if text.contains('\0') => Content::Other { bytes: count },
            Ok(text) if count <= MAX_SHOWN_BYTES.min(room / 2) => Content::Text(text),
            Ok(_) => Content::LongText { bytes: count },
            Err(_) => Content::Other { bytes: count },
        }
    };
    Ok(Attachment {
        path: format!("{FOLDER}/{id}/{name}"),
        content,
    })
}

impl Attachment {
    /// What the model gets in front of the message.
    pub fn for_model(&self) -> String {
        let content = match &self.content {
            Content::Text(text) => text.trim_end().to_owned(),
            Content::LongText { bytes } => format!(
                "[The person attached this text file. It has {bytes} bytes, so it is not shown \
                 here. Read what you need with read_file, or search it with grep.]"
            ),
            Content::Pdf => {
                "[The person attached this PDF. read_file returns its text.]".to_owned()
            }
            Content::Other { bytes } => format!(
                "[The person attached this file. It has {bytes} bytes and is not plain UTF-8 text. \
                 Try read_file, or use a command that can handle this kind of file.]"
            ),
        };
        format!("{START}\"{}\">\n{content}\n</attached>", self.path)
    }
}

/// How each text of [`Attachment::for_model`] begins.
pub const START: &str = "<attached path=";

/// The message of the user with the places of what came with it.
pub fn mention(message: &str, files: &[Attachment]) -> String {
    if files.is_empty() {
        return message.into();
    }
    let paths: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
    let attached = format!("[Attached: {}]", paths.join(", "));
    format!("{message}\n{attached}").trim_start().into()
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    let mut file = options.write(true).create_new(true).open(path)?;
    file.write_all(bytes)
}

/// Removes copies from long ago. Nothing depends on this, so errors do not matter.
fn remove_old(folder: &Path) {
    let Some(oldest) = SystemTime::now().checked_sub(KEPT) else {
        return;
    };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_own = name.len() == ID_LENGTH && name.chars().all(|c| c.is_ascii_hexdigit());
        // This does not follow links.
        let is_old = entry.metadata().is_ok_and(|meta| {
            meta.is_dir() && meta.modified().is_ok_and(|modified| modified < oldest)
        });
        if is_own && is_old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str, bytes: &[u8]) -> FileData {
        FileData {
            name: name.into(),
            data: BASE64_STANDARD.encode(bytes),
        }
    }

    #[test]
    fn each_kind_of_file_is_described() {
        let dir = tempfile::tempdir().unwrap();
        let root = paths::canonical(dir.path()).unwrap();
        let short = save(&root, &file("../a.txt", b"one\n"), usize::MAX).unwrap();
        assert!(short.path.starts_with(".pony/attachments/") && short.path.ends_with("/a.txt"));
        assert_eq!(fs::read(root.join(&short.path)).unwrap(), b"one\n");
        let shown = format!("<attached path=\"{}\">\none\n</attached>", short.path);
        assert_eq!(short.for_model(), shown);
        assert_eq!(
            fs::read(root.join(FOLDER).join(".gitignore")).unwrap(),
            b"*\n"
        );

        let long = vec![b'x'; 5_000];
        let small_model = save(&root, &file("b.txt", &long), 4_000).unwrap();
        assert!(small_model.for_model().contains("5000 bytes"));
        let pdf = save(&root, &file("c.pdf", b"%PDF-1.4\xff"), usize::MAX).unwrap();
        assert!(pdf.for_model().contains("PDF"));
        let other = save(&root, &file("d.zip", b"PK\x03\x04\xff"), usize::MAX).unwrap();
        assert!(other.for_model().contains("not plain UTF-8 text"));
        assert!(
            save(
                &root,
                &FileData {
                    name: "e".into(),
                    data: "?".into()
                },
                9
            )
            .is_err()
        );

        let both = mention("", &[short.clone(), pdf.clone()]);
        assert_eq!(both, format!("[Attached: {}, {}]", short.path, pdf.path));
        assert_eq!(mention("Look", &[]), "Look");
    }

    #[test]
    fn copies_from_long_ago_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let root = paths::canonical(dir.path()).unwrap();
        let old = save(&root, &file("a.txt", b"one"), usize::MAX).unwrap();
        let folder = root.join(&old.path);
        let folder = folder.parent().unwrap();
        let other = root.join(FOLDER).join("mine");
        fs::create_dir(&other).unwrap();
        let recent = save(&root, &file("b.txt", b"two"), usize::MAX).unwrap();
        assert!(folder.exists());
        #[cfg(unix)]
        {
            let long_ago = SystemTime::now() - 2 * KEPT;
            for folder in [folder, &other] {
                let opened = fs::File::open(folder).unwrap();
                opened.set_modified(long_ago).unwrap();
            }
            save(&root, &file("c.txt", b"three"), usize::MAX).unwrap();
            assert!(!folder.exists() && other.exists());
        }
        assert!(root.join(&recent.path).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_is_not_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = paths::canonical(dir.path()).unwrap();
        fs::create_dir(root.join(".pony")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join(FOLDER)).unwrap();
        assert!(save(&root, &file("a.txt", b"one"), usize::MAX).is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

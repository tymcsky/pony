//! Files that the user attaches to a message. The agent finds copies of them in the project, where
//! its tools and its commands can read them without asking.

use std::path::Path;

use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::FileData;
use pony_tools::keep;

const FOLDER: &str = ".pony/attachments";
/// A text that is not longer than this goes to the model at once.
const MAX_SHOWN_BYTES: usize = 16_000;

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
    let path = keep(root, FOLDER, &file.name, &bytes)?;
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
    Ok(Attachment { path, content })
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

#[cfg(test)]
mod tests {
    use std::fs;

    use pony_tools::paths;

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
}

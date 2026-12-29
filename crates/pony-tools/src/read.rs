use std::{
    fmt::Write,
    fs, io,
    panic::{AssertUnwindSafe, catch_unwind},
    path::{Path, PathBuf},
};

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use pdf_extract::{Document, PlainTextOutput, output_doc_page};
use pony_protocol::model::{FileData, ImageData, ToolSpec};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, missing, parse, paths,
};

const MAX_LINES: usize = 2000;
const MAX_LINE_CHARS: usize = 2000;
const MAX_OUTPUT_BYTES: usize = 100_000;
/// How many names of a folder come back.
const MAX_NAMES: usize = 200;
const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_IMAGE_BYTES: usize = 5 * 1024 * 1024;

pub struct ReadFile;

#[derive(Deserialize)]
struct Input {
    path: String,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

struct Read {
    path: PathBuf,
    offset: usize,
    /// How many lines the model asked for.
    limit: Option<usize>,
}

impl Tool for ReadFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_file".into(),
            description: format!(
                "Reads a text file, an image (PNG, JPEG, GIF, WebP) or the text of a PDF. Text \
                 comes back with line \
                 numbers, which are not part of the file. A long file comes in parts of at most \
                 {MAX_LINES} lines: use offset for the next part, or grep to find the lines you \
                 need. Do not read a part again that you already have."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "path": {"type": "string", "description": "Relative to the project folder, or absolute"},
                    "offset": {"type": "integer", "minimum": 1, "description": "The first line to read, counted from 1"},
                    "limit": {"type": "integer", "minimum": 1, "description": "How many lines to read"},
                },
                "required": ["path"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        let path = context.resolve(&input.path)?;
        let offset = input.offset.unwrap_or(1).max(1);
        let mut title = format!("Read {}", paths::display(&context.root, &path));
        if offset > 1 {
            write!(title, ":{offset}").unwrap();
        }
        Ok(Prepared {
            access: Access::Read(path.clone()),
            title,
            diff: None,
            action: Box::new(Read {
                path,
                offset,
                limit: input.limit.map(|lines| lines.clamp(1, MAX_LINES)),
            }),
        })
    }
}

#[async_trait]
impl Action for Read {
    async fn run(self: Box<Self>, context: &ToolContext, _: Running) -> ToolOutput {
        self.read(context).unwrap_or_else(ToolOutput::error)
    }
}

impl Read {
    fn read(&self, context: &ToolContext) -> Result<ToolOutput, String> {
        let name = paths::display(&context.root, &self.path);
        let meta = fs::metadata(&self.path).map_err(|error| {
            let instead = match error.kind() {
                io::ErrorKind::NotFound => missing::same_name(context, &self.path),
                _ => None,
            };
            let instead = instead.map_or(String::new(), |instead| format!(". {instead}"));
            format!("Cannot read {name}: {error}{instead}")
        })?;
        if meta.is_dir() {
            let list = names_in(&self.path).map_err(|e| format!("Cannot read {name}: {e}"))?;
            return Ok(ToolOutput::ok(format!("{name} is a folder with:\n{list}")));
        }
        // Reading a pipe or a device could block forever.
        if !meta.is_file() {
            return Err(format!("{name} is not a regular file."));
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!(
                "{name} has {} bytes, which is too large to read. Use grep to search it.",
                meta.len()
            ));
        }
        let bytes = fs::read(&self.path).map_err(|e| format!("Cannot read {name}: {e}"))?;
        if let Some(media_type) = image_type(&bytes) {
            return Ok(ToolOutput {
                text: format!("{name} ({media_type}, {} bytes)", bytes.len()),
                image: Some(encode_image(media_type, &bytes)?),
                is_error: false,
            });
        }
        if bytes.starts_with(b"%PDF-") {
            let text = pdf_text(&bytes).map_err(|why| format!("Cannot read {name}: {why}"))?;
            let max = context.result_limit(MAX_OUTPUT_BYTES);
            let text = self.numbered(&text, max, &name);
            return Ok(ToolOutput::ok(text));
        }
        let text = match utf16(&bytes) {
            Some(text) => text.into(),
            None if bytes.iter().take(8000).any(|byte| *byte == 0) => {
                return Err(format!("{name} is a binary file."));
            }
            None => String::from_utf8_lossy(&bytes),
        };
        let output = {
            let max = context.result_limit(MAX_OUTPUT_BYTES);
            self.numbered(&text, max, &name)
        };
        // A small model that finds its own new code here takes it for the old one, and makes its change again.
        let note = match context.has_own_change(&self.path, &bytes) {
            true => "\n[Your last change is already in this.]",
            false => "",
        };
        context.mark_seen(&self.path, bytes);
        Ok(ToolOutput::ok(output + note))
    }

    /// The lines that the model gets. If it opens a very long file without saying which part it needs, it only
    /// gets enough to see what the lines look like.
    fn numbered(&self, text: &str, max: usize, name: &str) -> String {
        let is_first_look = self.offset == 1 && self.limit.is_none();
        let max = match is_first_look && text.len() / max.max(1) > MANY_PARTS {
            true => max.min(FIRST_LOOK_BYTES),
            false => max,
        };
        number_lines(
            text,
            self.offset,
            self.limit.unwrap_or(MAX_LINES),
            max,
            name,
        )
    }
}

/// What is in a folder, in the order of the names. Folders end with a slash.
fn names_in(folder: &Path) -> io::Result<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let end = if entry.path().is_dir() { "/" } else { "" };
        names.push(format!("{}{end}\n", entry.file_name().to_string_lossy()));
    }
    names.sort_unstable();
    let more = names.len().saturating_sub(MAX_NAMES);
    names.truncate(MAX_NAMES);
    let mut list = names.concat();
    if more > 0 {
        writeln!(
            list,
            "[There are {more} more. Use glob to find some of them.]"
        )
        .unwrap();
    }
    Ok(match list.is_empty() {
        true => "(nothing)\n".into(),
        false => list,
    })
}

/// The text of a PDF, page by page.
fn pdf_text(bytes: &[u8]) -> Result<String, String> {
    // The library gives up on some unusual files with a panic.
    let read = |work: &mut dyn FnMut() -> Result<String, String>| {
        catch_unwind(AssertUnwindSafe(work)).unwrap_or(Err("the PDF is damaged or unusual".into()))
    };
    let mut document = None;
    read(&mut || {
        let mut opened = Document::load_mem(bytes).map_err(|error| error.to_string())?;
        if opened.is_encrypted() {
            let locked = "the PDF is protected with a password";
            opened.decrypt("").map_err(|_| locked.to_owned())?;
        }
        document = Some(opened);
        Ok(String::new())
    })?;
    let document = document.ok_or("the PDF is empty")?;
    let (mut text, mut found) = (String::new(), false);
    for page in document.get_pages().into_keys() {
        let content = read(&mut || {
            let mut content = String::new();
            let mut output = PlainTextOutput::new(&mut content);
            output_doc_page(&document, &mut output, page).map_err(|error| error.to_string())?;
            Ok(content)
        });
        writeln!(text, "[Page {page}]").unwrap();
        match content {
            Ok(content) => {
                found |= !content.trim().is_empty();
                // There is an empty line after each line of many files.
                for line in content.lines().filter(|line| !line.trim().is_empty()) {
                    writeln!(text, "{}", line.trim_end()).unwrap();
                }
            }
            Err(why) => {
                found = true;
                writeln!(text, "[This page cannot be read: {why}]").unwrap();
            }
        }
    }
    match found {
        true => Ok(text),
        false => Err("the PDF has no text, only pictures of its pages".into()),
    }
}

/// The text of a file that starts with a mark for UTF-16, as Windows PowerShell writes them.
fn utf16(bytes: &[u8]) -> Option<String> {
    let (mark, rest) = bytes.split_at_checked(2)?;
    let unit: fn([u8; 2]) -> u16 = match mark {
        [0xff, 0xfe] => u16::from_le_bytes,
        [0xfe, 0xff] => u16::from_be_bytes,
        _ => return None,
    };
    let units: Vec<u16> = rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect();
    Some(String::from_utf16_lossy(&units))
}

/// From how many more parts on a model should not read a file to its end. A small one would, until its
/// conversation is full of lines that say the same.
const MANY_PARTS: usize = 5;
/// How much of such a file the model gets at first.
const FIRST_LOOK_BYTES: usize = 5_000;

pub fn number_lines(text: &str, offset: usize, limit: usize, max: usize, name: &str) -> String {
    let total = text.lines().count();
    if total == 0 {
        return format!("{name} is empty.");
    }
    if offset > total {
        return format!("{name} has only {total} lines.");
    }
    let mut output = String::new();
    let mut last = offset - 1;
    for (index, line) in text.lines().enumerate().skip(offset - 1).take(limit) {
        if output.len() > max {
            break;
        }
        last = index + 1;
        write!(output, "{last}\t").unwrap();
        match line.char_indices().nth(MAX_LINE_CHARS) {
            Some((end, _)) => writeln!(output, "{} [line cut off]", &line[..end]).unwrap(),
            None => writeln!(output, "{line}").unwrap(),
        }
    }
    if last < total {
        let rest: usize = text.lines().skip(last).map(|line| line.len() + 1).sum();
        let next = match rest / max.max(1) {
            MANY_PARTS.. => format!(
                "The rest has {} KB, so do not read it all. Find lines with grep. To count, compare or \
                 sort them, write a short script and run it.",
                rest / 1000
            ),
            _ => format!(
                "For more, continue with offset {}, or search the file with grep.",
                last + 1
            ),
        };
        writeln!(
            output,
            "[These are lines {offset} to {last} of {total}. {next}]"
        )
        .unwrap();
    }
    output
}

fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("image/png"),
        [0xff, 0xd8, 0xff, ..] => Some("image/jpeg"),
        [b'G', b'I', b'F', b'8', ..] => Some("image/gif"),
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => Some("image/webp"),
        _ => None,
    }
}

fn encode_image(media_type: &str, bytes: &[u8]) -> Result<ImageData, String> {
    if bytes.len() > MAX_IMAGE_BYTES {
        return Err(format!(
            "The image has {} bytes. The limit is {MAX_IMAGE_BYTES}.",
            bytes.len()
        ));
    }
    Ok(ImageData {
        media_type: media_type.into(),
        data: BASE64_STANDARD.encode(bytes),
    })
}

/// What the user attaches to a message: pictures, which the model sees, and other files.
#[derive(Clone, Debug, Default)]
pub struct Attached {
    pub images: Vec<ImageData>,
    pub files: Vec<FileData>,
}

impl Attached {
    /// Adds a file. The error is a message for the user.
    pub fn add(&mut self, path: &Path) -> Result<(), String> {
        let shown = path.display();
        let meta = fs::metadata(path).map_err(|e| format!("Cannot read {shown}: {e}"))?;
        // Reading a pipe or a device could block forever.
        if !meta.is_file() {
            return Err(format!("{shown} is not a file."));
        }
        if meta.len() > MAX_FILE_BYTES {
            return Err(format!("{shown} is larger than 20 MB."));
        }
        let bytes = fs::read(path).map_err(|e| format!("Cannot read {shown}: {e}"))?;
        if let Some(media_type) = image_type(&bytes) {
            self.images.push(encode_image(media_type, &bytes)?);
            return Ok(());
        }
        let name = path.file_name().unwrap_or_default();
        self.files.push(FileData {
            name: name.to_string_lossy().into_owned(),
            data: BASE64_STANDARD.encode(bytes),
        });
        Ok(())
    }

    pub fn len(&self) -> usize {
        self.images.len() + self.files.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[tokio::test]
    async fn long_files_are_read_in_parts() {
        let text: String = (1..=2500).map(|n| format!("line {n}\n")).collect();
        let project = Project::new(&[("long.txt", &text)]);
        let output = project.call(&ReadFile, json!({"path": "long.txt"})).await;
        assert!(output.text.starts_with("1\tline 1\n"));
        assert!(output.text.contains("continue with offset 2001"));
        let input = json!({"path": "long.txt", "offset": 2500});
        assert_eq!(
            project.call(&ReadFile, input).await.text,
            "2500\tline 2500\n"
        );
    }

    #[test]
    fn a_file_with_very_many_lines_is_for_a_script() {
        let text = "req-1 connection taken\n".repeat(1000);
        let start = number_lines(&text, 1, MAX_LINES, 2_000, "a.log");
        assert!(start.contains("write a short script"), "{start}");
        // The end is worth reading.
        let end = number_lines(&text, 900, 10, 2_000, "a.log");
        assert!(end.contains("continue with offset 910"), "{end}");
    }

    #[tokio::test]
    async fn a_very_long_file_begins_with_a_short_look() {
        let text = "req-1 connection taken\n".repeat(10_000);
        let project = Project::new(&[("a.log", &text)]);
        project.context.limit_results(20_000);
        let read = async |input| project.call(&ReadFile, input).await.text.len();
        let look = read(json!({"path": "a.log"})).await;
        assert!((5_000..6_000).contains(&look), "{look}");
        // It gets what it asks for.
        assert!(read(json!({"path": "a.log", "offset": 100})).await > 20_000);
        assert!(read(json!({"path": "a.log", "limit": 700})).await > 15_000);
    }

    #[tokio::test]
    async fn a_file_in_another_folder_is_named() {
        let project = Project::new(&[("src/page.js", "")]);
        let output = project.call(&ReadFile, json!({"path": "page.js"})).await;
        assert!(output.is_error);
        assert!(
            output.text.ends_with("Did you mean src/page.js?"),
            "{}",
            output.text
        );
    }

    #[tokio::test]
    async fn a_folder_is_listed() {
        let project = Project::new(&[("b.txt", ""), ("a/deep.txt", "")]);
        let output = project.call(&ReadFile, json!({"path": "."})).await;
        assert!(!output.is_error);
        assert!(
            output.text.ends_with("is a folder with:\na/\nb.txt\n"),
            "{}",
            output.text
        );
        std::fs::create_dir(project.dir.path().join("empty")).unwrap();
        let output = project.call(&ReadFile, json!({"path": "empty"})).await;
        assert_eq!(output.text, "empty is a folder with:\n(nothing)\n");
    }

    #[tokio::test]
    async fn utf16_is_text() {
        let project = Project::new(&[]);
        let bytes: Vec<u8> = "\u{feff}é\r\nb\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(project.dir.path().join("out.txt"), bytes).unwrap();
        let output = project.call(&ReadFile, json!({"path": "out.txt"})).await;
        assert_eq!(output.text, "1\té\n2\tb\n");
    }

    /// A PDF with a page for each text.
    fn pdf(pages: &[&str]) -> Vec<u8> {
        let count = pages.len();
        let mut objects = vec![
            "<</Type/Catalog/Pages 2 0 R>>".to_owned(),
            format!(
                "<</Type/Pages/Count {count}/Kids[{}]>>",
                (0..count).fold(String::new(), |all, at| format!("{all}{} 0 R ", 4 + 2 * at))
            ),
            "<</Type/Font/Subtype/Type1/BaseFont/Helvetica/Encoding/WinAnsiEncoding>>".to_owned(),
        ];
        for (at, text) in pages.iter().enumerate() {
            objects.push(format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 300 300]/Contents {} 0 R\
                 /Resources<</Font<</F1 3 0 R>>>>>>",
                5 + 2 * at
            ));
            let stream = format!("BT /F1 12 Tf 20 200 Td ({text}) Tj ET");
            let length = stream.len();
            objects.push(format!("<</Length {length}>>stream\n{stream}\nendstream"));
        }
        let mut file = "%PDF-1.4\n".to_owned();
        let mut table = String::new();
        for (at, object) in objects.iter().enumerate() {
            writeln!(table, "{:010} 00000 n ", file.len()).unwrap();
            write!(file, "{} 0 obj\n{object}\nendobj\n", at + 1).unwrap();
        }
        let (start, size) = (file.len(), objects.len() + 1);
        write!(
            file,
            "xref\n0 {size}\n0000000000 65535 f \n{table}trailer\n<</Size {size}/Root 1 0 R>>\n\
             startxref\n{start}\n%%EOF\n"
        )
        .unwrap();
        file.into_bytes()
    }

    #[tokio::test]
    async fn a_pdf_is_read_as_text() {
        let project = Project::new(&[("broken.pdf", "%PDF-1.4\nnothing")]);
        let file = project.dir.path().join("two.pdf");
        std::fs::write(file, pdf(&["The first page", "And another"])).unwrap();
        let output = project.call(&ReadFile, json!({"path": "two.pdf"})).await;
        assert_eq!(
            output.text,
            "1\t[Page 1]\n2\tThe first page\n3\t[Page 2]\n4\tAnd another\n"
        );
        let file = project.dir.path().join("empty.pdf");
        std::fs::write(file, pdf(&[""])).unwrap();
        for (path, why) in [("empty.pdf", "has no text"), ("broken.pdf", "Cannot read")] {
            let output = project.call(&ReadFile, json!({"path": path})).await;
            assert!(
                output.is_error && output.text.contains(why),
                "{}",
                output.text
            );
        }
    }

    #[tokio::test]
    async fn images_and_binaries_are_told_apart() {
        let project = Project::new(&[("binary.bin", "a\0b")]);
        std::fs::write(project.dir.path().join("p.png"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
        let mut attached = Attached::default();
        for name in ["p.png", "binary.bin"] {
            attached.add(&project.dir.path().join(name)).unwrap();
        }
        assert!(attached.add(project.dir.path()).is_err());
        assert_eq!((attached.images.len(), attached.len()), (1, 2));
        assert_eq!(attached.files[0].name, "binary.bin");
        let image = project.call(&ReadFile, json!({"path": "p.png"})).await;
        assert_eq!(image.image.unwrap().media_type, "image/png");
        assert!(
            project
                .call(&ReadFile, json!({"path": "binary.bin"}))
                .await
                .is_error
        );
        assert!(
            project
                .call(&ReadFile, json!({"path": "none"}))
                .await
                .is_error
        );
    }
}

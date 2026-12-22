use std::{fmt::Write, fs, path::Path, path::PathBuf};

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::model::{ImageData, ToolSpec};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, parse, paths};

const MAX_LINES: usize = 2000;
const MAX_LINE_CHARS: usize = 2000;
const MAX_OUTPUT_BYTES: usize = 100_000;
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
    limit: usize,
}

impl Tool for ReadFile {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_file".into(),
            description: format!(
                "Reads a text file or an image (PNG, JPEG, GIF, WebP). Text comes back with line \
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
        let path = paths::resolve(&context.root, &input.path)?;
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
                limit: input.limit.unwrap_or(MAX_LINES).clamp(1, MAX_LINES),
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
        let meta = fs::metadata(&self.path).map_err(|e| format!("Cannot read {name}: {e}"))?;
        if meta.is_dir() {
            return Err(format!("{name} is a folder. Use glob to list its files."));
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
        let text = match utf16(&bytes) {
            Some(text) => text.into(),
            None if bytes.iter().take(8000).any(|byte| *byte == 0) => {
                return Err(format!("{name} is a binary file."));
            }
            None => String::from_utf8_lossy(&bytes),
        };
        let output = {
            let max = context.result_limit(MAX_OUTPUT_BYTES);
            number_lines(&text, self.offset, self.limit, max, &name)
        };
        context.mark_seen(&self.path, bytes);
        Ok(ToolOutput::ok(output))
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

fn number_lines(text: &str, offset: usize, limit: usize, max: usize, name: &str) -> String {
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
        writeln!(
            output,
            "[These are lines {offset} to {last} of {total}. For more, continue with offset {}, or \
             search the file with grep.]",
            last + 1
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

/// Loads an image that the user attached.
pub fn load_image(path: &Path) -> Result<ImageData, String> {
    let bytes = fs::read(path).map_err(|e| format!("Cannot read {}: {e}", path.display()))?;
    let media_type = image_type(&bytes)
        .ok_or_else(|| format!("{} is not a PNG, JPEG, GIF or WebP image", path.display()))?;
    encode_image(media_type, &bytes)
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

    #[tokio::test]
    async fn images_and_binaries_are_told_apart() {
        let project = Project::new(&[("binary.bin", "a\0b")]);
        std::fs::write(project.dir.path().join("p.png"), b"\x89PNG\r\n\x1a\n\0\0").unwrap();
        let image = project.call(&ReadFile, json!({"path": "p.png"})).await;
        assert_eq!(image.image.unwrap().media_type, "image/png");
        assert!(
            project
                .call(&ReadFile, json!({"path": "binary.bin"}))
                .await
                .is_error
        );
        assert!(project.call(&ReadFile, json!({"path": "."})).await.is_error);
        assert!(
            project
                .call(&ReadFile, json!({"path": "none"}))
                .await
                .is_error
        );
    }
}

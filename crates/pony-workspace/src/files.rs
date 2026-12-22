//! Looking at files and changing them by hand.

use std::{
    collections::HashSet,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::Path,
};

use base64::{Engine, prelude::BASE64_STANDARD};
use ignore::WalkBuilder;
use pony_tools::paths;
use serde::{Deserialize, Serialize};

use crate::Workspace;

/// Larger files are not opened.
pub const MAX_TEXT: u64 = 2 * 1024 * 1024;
const MAX_IMAGE: u64 = 10 * 1024 * 1024;
/// A search looks at this many files at most.
const MAX_SEARCHED: usize = 50_000;
const BOM: &str = "\u{feff}";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub name: String,
    /// The path in the project, with `/` between its parts.
    pub path: String,
    pub is_folder: bool,
    /// Whether `.gitignore` names it.
    pub ignored: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileContent {
    pub path: String,
    pub size: u64,
    /// `None` if the file is not text, or too large.
    pub text: Option<String>,
    /// An image, as a `data:` address.
    pub image: Option<String>,
    /// Names this content. A write with it fails if the file has changed since.
    pub version: String,
}

fn version(bytes: &[u8]) -> String {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn image_type(path: &Path) -> Option<&'static str> {
    let extension = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "ico" => "image/x-icon",
        "bmp" => "image/bmp",
        _ => return None,
    })
}

impl Workspace {
    /// The files and folders in a folder of the project, folders first.
    pub fn list(&self, folder: &str) -> Result<Vec<Entry>, String> {
        let full = self.resolve(folder)?;
        let known: HashSet<_> = WalkBuilder::new(&full)
            .max_depth(Some(1))
            .hidden(false)
            .build()
            .filter_map(|entry| Some(entry.ok()?.into_path()))
            .collect();
        let entries = fs::read_dir(&full).map_err(|error| format!("Cannot open it: {error}"))?;
        let mut entries: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.file_name() != ".git")
            .map(|entry| Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path: paths::display(&self.root, &entry.path()),
                is_folder: entry.path().is_dir(),
                ignored: !known.contains(&entry.path()),
            })
            .collect();
        entries.sort_by_key(|entry| (!entry.is_folder, entry.name.to_lowercase()));
        Ok(entries)
    }

    pub fn read(&self, path: &str) -> Result<FileContent, String> {
        let full = self.resolve(path)?;
        let cannot = |error| format!("Cannot open {path}: {error}");
        let meta = fs::metadata(&full).map_err(cannot)?;
        if !meta.is_file() {
            return Err(format!("{path} is not a file."));
        }
        let mut content = FileContent {
            path: paths::display(&self.root, &full),
            size: meta.len(),
            text: None,
            image: None,
            version: String::new(),
        };
        let image = image_type(&full);
        let limit = image.map_or(MAX_TEXT, |_| MAX_IMAGE);
        if meta.len() > limit {
            return Ok(content);
        }
        let bytes = fs::read(&full).map_err(cannot)?;
        content.version = version(&bytes);
        if let Some(kind) = image {
            let data = BASE64_STANDARD.encode(&bytes);
            content.image = Some(format!("data:{kind};base64,{data}"));
        } else if !bytes.contains(&0)
            && let Ok(text) = String::from_utf8(bytes)
        {
            content.text = Some(match text.strip_prefix(BOM) {
                Some(rest) => rest.into(),
                None => text,
            });
        }
        Ok(content)
    }

    /// Replaces the text of a file that was read before. Line endings and a byte order mark stay
    /// as they were. Returns the new version.
    pub fn write(&self, path: &str, text: &str, expected: &str) -> Result<String, String> {
        let full = self.resolve(path)?;
        if full
            .strip_prefix(&self.root)
            .is_ok_and(|path| path.starts_with(".git"))
        {
            return Err("Git's own files cannot be changed here.".into());
        }
        let old = fs::read(&full).map_err(|error| format!("Cannot open {path}: {error}"))?;
        if version(&old) != expected {
            return Err(format!("{path} has changed since you opened it."));
        }
        let old = String::from_utf8(old).map_err(|_| format!("{path} is not text."))?;
        let mut new = text.replace("\r\n", "\n");
        if old.contains("\r\n") {
            new = new.replace('\n', "\r\n");
        }
        if old.starts_with(BOM) {
            new.insert_str(0, BOM);
        }
        fs::write(&full, &new).map_err(|error| format!("Cannot save {path}: {error}"))?;
        Ok(version(new.as_bytes()))
    }

    /// The files whose path fits what the user typed, best first.
    pub fn find(&self, query: &str, limit: usize) -> Vec<String> {
        let query: Vec<char> = query
            .to_lowercase()
            .chars()
            .filter(|c| !c.is_whitespace())
            .map(|c| if c == '\\' { '/' } else { c })
            .collect();
        let walk = WalkBuilder::new(&self.root)
            .hidden(false)
            .filter_entry(|entry| entry.file_name() != ".git")
            .build();
        let mut found: Vec<_> = walk
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
            .take(MAX_SEARCHED)
            .filter_map(|entry| {
                let path = paths::display(&self.root, entry.path());
                Some((score(&path, &query)?, path))
            })
            .collect();
        found.sort_by(|a, b| {
            let key = |found: &(i32, String)| (-found.0, found.1.len());
            key(a).cmp(&key(b)).then_with(|| a.1.cmp(&b.1))
        });
        found.truncate(limit);
        found.into_iter().map(|(_, path)| path).collect()
    }
}

/// How well a path fits. `None` if the letters do not all appear in order.
fn score(path: &str, query: &[char]) -> Option<i32> {
    let lower = path.to_lowercase();
    let name = lower.rfind('/').map_or(0, |at| at + 1);
    let text: String = query.iter().collect();
    if text.is_empty() {
        return Some(0);
    }
    if let Some(at) = lower[name..].find(&text) {
        return Some(if at == 0 { 1000 } else { 800 });
    }
    if lower.contains(&text) {
        return Some(600);
    }
    let mut points = 0;
    let mut wanted = query.iter().peekable();
    let mut before = '/';
    let mut matched_before = false;
    for (at, c) in lower.char_indices() {
        let matches = wanted.peek() == Some(&&c);
        if matches {
            wanted.next();
            points += 1;
            points += 4 * i32::from(matched_before);
            points += 6 * i32::from(matches!(before, '/' | '_' | '-' | '.'));
            points += 2 * i32::from(at >= name);
        }
        matched_before = matches;
        before = c;
    }
    wanted.peek().is_none().then_some(points)
}

#[cfg(test)]
mod tests {
    use crate::testing::Project;

    #[test]
    fn folders_come_first_and_ignored_files_are_marked() {
        let project = Project::new(&[
            (".gitignore", "target/\n"),
            ("a.txt", ""),
            ("src/main.rs", ""),
            ("target/out", ""),
            (".git/HEAD", ""),
        ]);
        let entries = project.workspace.list("").unwrap();
        let shown: Vec<_> = entries
            .iter()
            .map(|entry| (entry.name.as_str(), entry.ignored))
            .collect();
        let expected = [
            ("src", false),
            ("target", true),
            (".gitignore", false),
            ("a.txt", false),
        ];
        assert_eq!(shown, expected);
        assert_eq!(
            project.workspace.list("src").unwrap()[0].path,
            "src/main.rs"
        );
    }

    #[test]
    fn files_outside_the_project_are_refused() {
        let project = Project::new(&[]);
        assert!(project.workspace.read("../x").is_err());
        assert!(project.workspace.list("..").is_err());
    }

    #[test]
    fn saving_keeps_line_endings_and_notices_other_changes() {
        let project = Project::new(&[("a.txt", "\u{feff}one\r\ntwo\r\n")]);
        let opened = project.workspace.read("a.txt").unwrap();
        assert_eq!(opened.text.as_deref(), Some("one\r\ntwo\r\n"));
        let saved = project
            .workspace
            .write("a.txt", "one\n2\n", &opened.version)
            .unwrap();
        let path = project.folder.path().join("a.txt");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            "\u{feff}one\r\n2\r\n".as_bytes()
        );
        assert_eq!(project.workspace.read("a.txt").unwrap().version, saved);
        let error = project.workspace.write("a.txt", "x", &opened.version);
        assert!(error.unwrap_err().contains("has changed"));
    }

    #[test]
    fn binary_files_and_images_are_not_text() {
        let project = Project::new(&[("a.bin", "a\0b"), ("a.png", "png")]);
        let read = |path| project.workspace.read(path).unwrap();
        assert_eq!(read("a.bin").text, None);
        let image = read("a.png").image.unwrap();
        assert_eq!(image, "data:image/png;base64,cG5n");
    }

    #[test]
    fn the_best_match_comes_first() {
        let project = Project::new(&[
            ("src/thread/turn.rs", ""),
            ("src/tui/return.rs", ""),
            ("docs/turning.md", ""),
            ("README.md", ""),
        ]);
        let find = |query| project.workspace.find(query, 10);
        assert_eq!(
            find("turn"),
            ["docs/turning.md", "src/thread/turn.rs", "src/tui/return.rs"]
        );
        assert_eq!(find("thrtu"), ["src/thread/turn.rs"]);
        assert_eq!(find("").len(), 4);
        assert_eq!(find("xyz"), [""; 0]);
    }
}

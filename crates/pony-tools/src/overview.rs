//! Names the files of a project, for the start of a conversation. Without that, a small model spends its
//! first steps on finding out what is there, or guesses paths.

use std::{collections::BTreeMap, path::Path};

use crate::search;

/// A folder that holds more, such as a home folder, would take long to go through.
const MAX_FILES: usize = 5_000;
/// How long the list can be. Reading it has to cost less than the searches that it saves.
const MAX_BYTES: usize = 2_000;
/// How deep the folders of a large project are named.
const MAX_DEPTH: usize = 4;

/// The files below each folder, by the path of the folder.
type Folders = BTreeMap<String, Vec<String>>;

/// The files of the project, or only its folders if there are many. `None` if it is empty.
pub fn overview(root: &Path) -> Option<String> {
    let mut paths: Vec<_> = search::walk(root).take(MAX_FILES + 1).collect();
    let is_cut = paths.len() > MAX_FILES;
    paths.truncate(MAX_FILES);
    let mut folders = Folders::new();
    for path in &paths {
        let Ok(path) = path.strip_prefix(root) else {
            continue;
        };
        let path = path.to_string_lossy().replace('\\', "/");
        // A name can be made to look like something that Pony says.
        if path.contains(|c: char| c.is_control() || matches!(c, '<' | '>')) {
            continue;
        }
        let (folder, name) = path.rsplit_once('/').unwrap_or((".", &path));
        folders.entry(folder.into()).or_default().push(name.into());
    }
    if folders.is_empty() {
        return None;
    }
    let all = with_names(&folders);
    if !is_cut && all.len() <= MAX_BYTES {
        return Some(format!("All files, by folder:\n{all}"));
    }
    let intro = match is_cut {
        true => "The first folders, with how many files are in each. There are more:",
        false => "The folders, with how many files are in each:",
    };
    let short = (1..=MAX_DEPTH)
        .rev()
        .map(|depth| with_counts(&folders, depth))
        .find(|text| text.len() <= MAX_BYTES)
        .unwrap_or_else(|| cut(&with_counts(&folders, 1)));
    Some(format!("{intro}\n{short}"))
}

fn with_names(folders: &Folders) -> String {
    let lines = folders
        .iter()
        .map(|(folder, names)| format!("{folder}/: {}\n", names.join(", ")));
    lines.collect()
}

/// The folders down to a depth. What lies deeper counts for the last one that is named.
fn with_counts(folders: &Folders, depth: usize) -> String {
    let mut counts = BTreeMap::<String, usize>::new();
    for (folder, names) in folders {
        let parts: Vec<&str> = folder.split('/').take(depth).collect();
        *counts.entry(parts.join("/")).or_default() += names.len();
    }
    let lines = counts
        .iter()
        .map(|(folder, count)| format!("{folder}/ {count}\n"));
    lines.collect()
}

/// As many whole lines as there is room for.
fn cut(text: &str) -> String {
    let mut short = String::new();
    for line in text.split_inclusive('\n') {
        if short.len() + line.len() > MAX_BYTES {
            short.push_str("...\n");
            break;
        }
        short.push_str(line);
    }
    short
}

#[cfg(test)]
mod tests {
    use super::*;

    fn overview_of(files: impl IntoIterator<Item = String>) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        for file in files {
            let path = dir.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "build/\n").unwrap();
        }
        overview(dir.path())
    }

    #[test]
    fn a_small_project_is_shown_as_a_whole() {
        let files = [".gitignore", "a.js", "src/b.js", "src/c.js", "build/d.js"];
        let text = overview_of(files.map(String::from)).unwrap();
        assert_eq!(text, "All files, by folder:\n./: a.js\nsrc/: b.js, c.js\n");
        assert_eq!(overview_of([]), None);
    }

    #[test]
    fn a_large_project_is_shown_by_its_folders() {
        let files = (0..300).map(|i| format!("src/part{}/deep/file{i}.rs", i % 3));
        let text = overview_of(files).unwrap();
        assert!(text.contains("src/part1/deep/ 100\n"), "{text}");
        assert!(!text.contains("file1.rs"), "{text}");

        let files = (0..300).map(|i| format!("folder{i}/file.rs"));
        let text = overview_of(files).unwrap();
        assert!(
            text.len() < MAX_BYTES + 100 && text.ends_with("...\n"),
            "{text}"
        );
    }
}

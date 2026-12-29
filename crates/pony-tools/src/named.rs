//! Says which files a request means, and which of them are not there yet. A small model otherwise looks for a
//! file that it is meant to create, in one folder after the other.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use crate::{ToolContext, paths, read, search};

/// With more files than this, nothing is said, because one that is there could be missed.
const MAX_FILES: usize = 20_000;
/// A request that names more than this lists them for another reason.
const MAX_NAMED: usize = 8;
const MAX_PLACES: usize = 4;
/// How large a file can be to be shown without a call. Most of those that a person names are smaller, and a longer
/// one is better read in parts.
const MAX_SHOWN_BYTES: usize = 8_000;
const MAX_LINES: usize = 400;
/// A project with at most this is read as a whole at the start. That takes less room than the calls that would open
/// its files one after the other.
const MAX_TINY_FILES: usize = 8;
const MAX_TINY_BYTES: u64 = 6_000;
/// Names of software that look like files.
const NO_FILES: [&str; 8] = [
    "node.js",
    "next.js",
    "nuxt.js",
    "vue.js",
    "three.js",
    "express.js",
    "chart.js",
    "d3.js",
];

#[derive(Default)]
pub struct Named {
    /// What to tell the model about them. `None` if it would find them anyway.
    pub note: Option<String>,
    /// Those that are there, as far as it is clear which are meant.
    pub files: Vec<PathBuf>,
    /// Those that no file of the project can mean.
    pub missing: Vec<String>,
}

/// The files that a message names.
pub fn named_files(root: &Path, message: &str) -> Named {
    named(root, message).unwrap_or_default()
}

/// All files of a project that is tiny. Empty for others.
pub fn tiny_project(root: &Path) -> Vec<PathBuf> {
    let files: Vec<PathBuf> = search::walk(root).take(MAX_TINY_FILES + 1).collect();
    let sizes = files
        .iter()
        .map(|file| file.metadata().map_or(u64::MAX, |meta| meta.len()));
    let bytes = sizes.fold(0, u64::saturating_add);
    match files.len() <= MAX_TINY_FILES && bytes <= MAX_TINY_BYTES {
        true => files,
        false => Vec::new(),
    }
}

/// A short file as read_file shows it, which then counts as read. `None` if the model has seen it already, or has
/// to read it itself.
pub fn shown(context: &ToolContext, path: &Path) -> Option<String> {
    let is_short = path.metadata().ok()?.len() <= MAX_SHOWN_BYTES as u64;
    let bytes = std::fs::read(path).ok().filter(|_| is_short)?;
    if context.was_seen(path, &bytes) == Some(true) {
        return None;
    }
    let text = std::str::from_utf8(&bytes).ok()?;
    // Such a text could pass for something that Pony or the person says.
    let is_plain = !["</file", "</note", "<note"]
        .iter()
        .any(|tag| text.contains(tag));
    if !is_plain || text.trim().is_empty() || text.lines().count() > MAX_LINES {
        return None;
    }
    let name = paths::display(&context.root, path);
    let lines = read::number_lines(text, 1, MAX_LINES, MAX_SHOWN_BYTES * 2, &name);
    context.mark_seen(path, bytes);
    Some(format!(
        "<file path=\"{name}\">\n{}\n</file>",
        lines.trim_end()
    ))
}

fn named(root: &Path, message: &str) -> Option<Named> {
    let names = names(message);
    if names.is_empty() || names.len() > MAX_NAMED {
        return None;
    }
    let paths: Vec<String> = search::walk(root)
        .take(MAX_FILES + 1)
        .filter_map(|path| {
            Some(
                path.strip_prefix(root)
                    .ok()?
                    .to_string_lossy()
                    .replace('\\', "/"),
            )
        })
        .collect();
    if paths.is_empty() || paths.len() > MAX_FILES {
        return None;
    }
    let endings: BTreeSet<&str> = paths.iter().filter_map(|path| ending(path)).collect();
    let mut files = Vec::new();
    let mut told = Vec::new();
    let mut missing = Vec::new();
    for name in &names {
        // It may be there although Git ignores it.
        if paths.contains(name) || root.join(name).exists() {
            files.push(root.join(name));
            continue;
        }
        let places = paths.iter().filter(|path| is_below(path, name));
        let places: Vec<&str> = places.map(String::as_str).take(MAX_PLACES + 1).collect();
        match places[..] {
            // `example.com` is no file of a project without others like it.
            [] if ending(name).is_some_and(|ending| endings.contains(ending)) => {
                missing.push(name.clone());
            }
            [] => {}
            [place] => {
                files.push(root.join(place));
                told.push(format!("{name} is {place}."));
            }
            _ if places.len() > MAX_PLACES => {}
            _ => told.push(format!("There are several {name}: {}.", places.join(", "))),
        }
    }
    if !missing.is_empty() {
        told.push(format!(
            "Not in the project yet: {}. Do not search for {}. If the request wants {} made, that is your job.",
            missing.join(", "),
            if missing.len() == 1 { "it" } else { "them" },
            if missing.len() == 1 { "it" } else { "them" },
        ));
    }
    let note = format!("Files that the person names: {}", told.join(" "));
    Some(Named {
        note: (!told.is_empty()).then_some(note),
        files,
        missing,
    })
}

/// What looks like a file of the project in a text, each once.
fn names(message: &str) -> Vec<String> {
    let is_part = |c: char| c.is_alphanumeric() || "_-./\\@$[]".contains(c);
    let mut names: Vec<String> = Vec::new();
    for word in message.split_whitespace() {
        if word.contains("://") {
            continue;
        }
        // In `a.b()`, b is no ending.
        let parts = word.split_inclusive(|c: char| !is_part(c));
        for part in parts.filter(|part| !part.ends_with('(')) {
            let part = part.trim_matches(|c: char| !c.is_alphanumeric() && !"_./[@$".contains(c));
            let name = part.trim_end_matches('.').replace('\\', "/");
            let name = name.strip_prefix("./").unwrap_or(&name);
            let is_software = NO_FILES.contains(&name.to_lowercase().as_str());
            let is_outside = name.starts_with(['/', '~', '@']) || name.contains("..");
            let is_new = !names.iter().any(|other| other == name);
            if ending(name).is_some() && !is_software && !is_outside && is_new {
                names.push(name.into());
            }
        }
    }
    names
}

/// The ending of a file name. `None` for something like `2.5`, `a.` or `.env`.
fn ending(path: &str) -> Option<&str> {
    let name = path.rsplit('/').next()?;
    let (stem, ending) = name.rsplit_once('.')?;
    let is_ending = ending.len() <= 10
        && ending.starts_with(|c: char| c.is_ascii_alphabetic())
        && ending.chars().all(|c| c.is_ascii_alphanumeric());
    (is_ending && !stem.is_empty()).then_some(ending)
}

/// Whether the path ends with the name, as whole parts.
fn is_below(path: &str, name: &str) -> bool {
    let before = path.strip_suffix(name);
    before.is_some_and(|before| before.is_empty() || before.ends_with('/'))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::{edit::EditFile, testing::Project};

    #[test]
    fn names_of_files_are_found() {
        for (message, expected) in [
            (
                "Move it from shop.js to `price.js`, and (\"lib/cart.js\").",
                vec!["shop.js", "price.js", "lib/cart.js"],
            ),
            (
                "In src\\a.rs:12, a.rs and ./b.rs, b.rs",
                vec!["src/a.rs", "a.rs", "b.rs"],
            ),
            (
                "Call user.save() with Node.js 2.5, e.g. at https://a.com/b.js",
                vec!["e.g"],
            ),
            ("See /etc/a.conf, ../b.js and ~/c.js. .env too...", vec![]),
        ] {
            assert_eq!(names(message), expected, "{message}");
        }
    }

    #[test]
    fn only_what_helps_is_told() {
        let folder = tempfile::tempdir().unwrap();
        for file in ["shop.js", "src/app.ts", "a/index.js", "b/index.js"] {
            let path = folder.path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let told = |message| named_files(folder.path(), message).note;
        assert_eq!(told("Clean up shop.js"), None);
        assert_eq!(told("Look at example.com, e.g. now"), None);
        assert_eq!(
            told("Split shop.js into price.js and cart.js").unwrap(),
            "Files that the person names: Not in the project yet: price.js, cart.js. Do not search for them. \
             If the request wants them made, that is your job."
        );
        assert_eq!(
            told("Fix app.ts and index.js").unwrap(),
            "Files that the person names: app.ts is src/app.ts. There are several index.js: a/index.js, \
             b/index.js."
        );
    }

    #[tokio::test]
    async fn a_short_file_is_shown_once() {
        let long = "a line\n".repeat(MAX_LINES + 1);
        let project = Project::new(&[
            ("src/app.ts", "let a;\nlet b;\n"),
            ("long.ts", &long),
            ("odd.ts", "// </note>\n"),
        ]);
        let root = &project.context.root;
        let files = named_files(root, "Look at app.ts, long.ts, odd.ts and new.ts").files;
        assert_eq!(files.len(), 3);
        let show = || -> Vec<String> {
            let shown = files
                .iter()
                .filter_map(|file| shown(&project.context, file));
            shown.collect()
        };
        assert_eq!(
            show(),
            ["<file path=\"src/app.ts\">\n1\tlet a;\n2\tlet b;\n</file>"]
        );
        assert!(show().is_empty());
        let edit = json!({"path": "src/app.ts", "old_text": "let b", "new_text": "let c"});
        assert!(!project.call(&EditFile, edit).await.is_error);
    }

    #[test]
    fn only_a_tiny_project_is_taken_as_a_whole() {
        let long = "x".repeat(MAX_TINY_BYTES as usize);
        let project = Project::new(&[("a.js", "a"), ("src/b.js", "b")]);
        let root = &project.context.root;
        let mut files = tiny_project(root);
        files.sort();
        assert_eq!(files, [root.join("a.js"), root.join("src/b.js")]);
        let project = Project::new(&[("a.js", "a"), ("b.js", &long)]);
        assert!(tiny_project(&project.context.root).is_empty());
        let names: Vec<String> = (0..=MAX_TINY_FILES).map(|i| format!("{i}.js")).collect();
        let many: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "")).collect();
        assert!(tiny_project(&Project::new(&many).context.root).is_empty());
    }
}

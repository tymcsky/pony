//! Says which files a request means, and which of them are not there yet. A small model otherwise looks for a
//! file that it is meant to create, in one folder after the other.

use std::{collections::BTreeSet, path::Path};

use crate::search;

/// With more files than this, nothing is said, because one that is there could be missed.
const MAX_FILES: usize = 20_000;
/// A request that names more than this lists them for another reason.
const MAX_NAMED: usize = 8;
const MAX_PLACES: usize = 4;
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

/// What to tell the model about the files that a message names. `None` if it would find them anyway.
pub fn named_files(root: &Path, message: &str) -> Option<String> {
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
    let mut told = Vec::new();
    let mut missing = Vec::new();
    for name in &names {
        // It may be there although Git ignores it.
        if paths.contains(name) || root.join(name).exists() {
            continue;
        }
        let places = paths.iter().filter(|path| is_below(path, name));
        let places: Vec<&str> = places.map(String::as_str).take(MAX_PLACES + 1).collect();
        match places[..] {
            // `example.com` is no file of a project without others like it.
            [] if ending(name).is_some_and(|ending| endings.contains(ending)) => {
                missing.push(name.as_str());
            }
            [] => {}
            [place] => told.push(format!("{name} is {place}.")),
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
    (!told.is_empty()).then(|| format!("Files that the person names: {}", told.join(" ")))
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
    use super::*;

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
        let told = |message| named_files(folder.path(), message);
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
}

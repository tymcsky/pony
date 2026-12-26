//! Names the lines of the project that still use what a change took out of a file. After a rename, a small
//! model changes a few of them and forgets the rest, or finds them one failed run at a time.

use std::path::{Path, PathBuf};

use crate::{ToolContext, imports, paths, search, syntax};

/// With more, the change replaced a whole part, and a list of all that would help nobody.
const MAX_NAMES: usize = 3;
/// Shorter names stand for many things.
const MIN_LETTERS: usize = 4;
const MAX_FILES: usize = 2_000;
const MAX_LINES: usize = 12;
const MAX_LINE: usize = 160;

/// A file that still uses such a name.
struct User {
    path: PathBuf,
    /// The numbers and texts of the lines that have it.
    lines: Vec<(usize, String)>,
    /// Whether it imports the name from a place that does not have it.
    is_broken: bool,
}

/// What is left to do for names that this change took out, or that an earlier one did and that this one goes on
/// with. `None` if there is no such name.
pub async fn note(
    context: &ToolContext,
    path: &Path,
    before: &[u8],
    after: &[u8],
) -> Option<String> {
    if !path.starts_with(&context.root) {
        return None;
    }
    let gone = gone(path, before, after);
    let is_new = !gone.is_empty();
    let names = match is_new {
        true => gone,
        false => continued(context, before, after),
    };
    if names.is_empty() {
        return None;
    }
    let (root, wanted) = (context.root.clone(), names.clone());
    let users = tokio::task::spawn_blocking(move || users(&root, &wanted)).await;
    let users = users.expect("looking for names does not panic");
    if users.is_empty() && is_new {
        return None;
    }
    context.gone.lock().unwrap().extend(names.iter().cloned());
    let broken = users.iter().filter(|user| user.is_broken);
    let broken = broken.map(|user| user.path.clone());
    context.broken.lock().unwrap().extend(broken);
    let (names, are) = (
        names.join(", "),
        if names.len() == 1 { "is" } else { "are" },
    );
    let heading = match () {
        () if users.is_empty() => {
            return Some(format!(
                "[Nothing in the project names {names} any more.]\n"
            ));
        }
        () if is_new => format!(
            "{names} {are} no longer defined in {}, but these lines still use the old name. Change them too, \
             or put it back if you did not mean to rename or remove it",
            paths::display(&context.root, path)
        ),
        () => format!("These lines still name {names}"),
    };
    Some(format!("[{heading}:]\n{}", listed(&context.root, &users)))
}

/// What a file defined at its top before a change and does not define after it.
fn gone(path: &Path, before: &[u8], after: &[u8]) -> Vec<String> {
    let is_whole =
        syntax::parse(path, after).is_some_and(|(tree, _)| !tree.root_node().has_error());
    if !is_whole {
        return Vec::new();
    }
    let left = defined(path, after);
    let mut gone = defined(path, before);
    gone.retain(|name| name.chars().count() >= MIN_LETTERS && !left.contains(name));
    match gone.len() > MAX_NAMES {
        true => Vec::new(),
        false => gone,
    }
}

fn defined(path: &Path, content: &[u8]) -> Vec<String> {
    let mut names = syntax::definitions(path, content);
    names.extend(imports::made(path, content));
    names.sort();
    names.dedup();
    names
}

/// The names from earlier changes that this one took out of another place.
fn continued(context: &ToolContext, before: &[u8], after: &[u8]) -> Vec<String> {
    let count = |content: &[u8], name: &str| {
        let text = String::from_utf8_lossy(content);
        text.lines().filter(|line| has_word(line, name)).count()
    };
    let names = context.gone.lock().unwrap();
    let names = names.iter();
    names
        .filter(|name| count(after, name) < count(before, name))
        .cloned()
        .collect()
}

fn users(root: &Path, names: &[String]) -> Vec<User> {
    let mut users: Vec<User> = Vec::new();
    // A name that another file defines was moved, or is a common one. Then only wrong imports count.
    let mut elsewhere: Vec<&String> = Vec::new();
    for path in search::walk(root).take(MAX_FILES) {
        // Files with secrets need a permission of their own.
        if paths::is_sensitive(&path) || !is_small(&path) {
            continue;
        }
        let Some(text) = std::fs::read(&path)
            .ok()
            .and_then(|content| String::from_utf8(content).ok())
        else {
            continue;
        };
        let used: Vec<&String> = names.iter().filter(|name| has_word(&text, name)).collect();
        if used.is_empty() {
            continue;
        }
        let own = defined(&path, text.as_bytes());
        elsewhere.extend(used.iter().filter(|name| own.contains(name)));
        let used: Vec<&String> = used
            .into_iter()
            .filter(|name| !own.contains(name))
            .collect();
        let lines = (1..).zip(text.lines());
        let lines = lines.filter(|(_, line)| used.iter().any(|name| has_word(line, name)));
        let lines: Vec<_> = lines.map(|(at, line)| (at, line.to_owned())).collect();
        let errors = imports::new_errors(root, &path, None, text.as_bytes());
        let is_broken =
            errors.is_some_and(|errors| used.iter().any(|name| has_word(&errors, name)));
        users.push(User {
            path,
            lines,
            is_broken,
        });
    }
    let is_moved = |line: &str| elsewhere.iter().any(|name| has_word(line, name));
    for user in users.iter_mut().filter(|user| !user.is_broken) {
        user.lines.retain(|(_, line)| !is_moved(line));
    }
    users.retain(|user| !user.lines.is_empty());
    users
}

fn is_small(path: &Path) -> bool {
    let size = path.metadata().map(|meta| meta.len());
    size.is_ok_and(|size| size <= syntax::MAX_BYTES as u64)
}

fn listed(root: &Path, users: &[User]) -> String {
    let lines = users
        .iter()
        .flat_map(|user| user.lines.iter().map(|line| (&user.path, line)));
    let count = lines.clone().count();
    let mut text = String::new();
    for (path, (number, line)) in lines.take(MAX_LINES) {
        let line: String = line.trim().chars().take(MAX_LINE).collect();
        text.push_str(&format!(
            "{}:{number}: {line}\n",
            paths::display(root, path)
        ));
    }
    if count > MAX_LINES {
        text.push_str(&format!("[and {} more lines]\n", count - MAX_LINES));
    }
    text
}

/// Whether a text has the name, and not only as a part of a longer one.
fn has_word(text: &str, name: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    text.match_indices(name).any(|(at, _)| {
        !text[..at].ends_with(is_part) && !text[at + name.len()..].starts_with(is_part)
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{edit::EditFile, read::ReadFile, testing::Project};

    async fn edit(project: &Project, path: &str, old: &str, new: &str) -> String {
        project.call(&ReadFile, json!({ "path": path })).await;
        let input = json!({"path": path, "old_text": old, "new_text": new, "replace_all": true});
        project.call(&EditFile, input).await.text
    }

    #[tokio::test]
    async fn a_rename_is_followed_to_its_last_place() {
        let project = Project::new(&[
            ("user.js", "export const getUser = (id) => id;\n"),
            (
                "list.js",
                "import { getUser } from './user.js';\nexport const all = [1].map(getUser);\n",
            ),
            (
                "log.js",
                "import * as users from './user.js';\n\
                 export const getUserAgent = () => users.getUser(1);\n",
            ),
            ("README.md", "Call `getUser(id)`.\n"),
            ("node.txt", "getUserAgent\n"),
        ]);
        let first = edit(&project, "user.js", "getUser", "findUser").await;
        for line in ["README.md:1: Call", "list.js:1:", "list.js:2:", "log.js:2:"] {
            assert!(first.contains(line), "{line} is not in {first}");
        }
        assert!(!first.contains("node.txt"), "{first}");
        assert!(!first.contains("put that back"), "{first}");
        // This one would stop the program, so it is among the open mistakes.
        let open = project.context.mistakes().unwrap();
        assert!(open.contains("does not export getUser"), "{open}");

        let list = edit(&project, "list.js", "getUser", "findUser").await;
        assert!(list.contains("still name getUser"), "{list}");
        assert!(!list.contains("list.js:"), "{list}");
        assert_eq!(project.context.mistakes(), None);
        edit(&project, "log.js", "users.getUser", "users.findUser").await;
        let last = edit(&project, "README.md", "getUser", "findUser").await;
        assert!(
            last.contains("Nothing in the project names getUser"),
            "{last}"
        );
        let other = edit(&project, "README.md", "Call", "Use").await;
        assert!(!other.contains("getUser"), "{other}");
    }

    #[tokio::test]
    async fn a_name_that_other_files_define_too_counts_only_in_imports() {
        let project = Project::new(&[
            ("one.py", "def setup(): pass\ndef other(): pass\n"),
            ("two.py", "def setup(): pass\nsetup()\n"),
            ("three.py", "from one import setup\nsetup()\n"),
            ("four.py", "from two import setup\nsetup()\n"),
        ]);
        let text = edit(&project, "one.py", "def setup(): pass\n", "").await;
        assert!(text.contains("three.py:1:"), "{text}");
        assert!(!text.contains("two.py:"), "{text}");
        assert!(!text.contains("four.py:"), "{text}");
    }

    #[tokio::test]
    async fn nothing_is_said_about_names_that_nobody_uses() {
        let project = Project::new(&[("a.rs", "fn one_part() {}\nfn main() {}\n")]);
        let text = edit(&project, "a.rs", "fn one_part() {}\n", "").await;
        assert!(!text.contains("no longer defined"), "{text}");
        let broken = edit(&project, "a.rs", "fn main() {}", "fn main( {}").await;
        assert!(!broken.contains("no longer defined"), "{broken}");
    }
}

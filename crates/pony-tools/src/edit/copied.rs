//! Notices when the model writes a new file with a copy of code that the project has already. It then mostly
//! wants to move the code, and would go on to take it out of the old file by hand.

use std::path::Path;

use serde_json::json;

use crate::{ToolContext, imports, paths};

pub async fn note(context: &ToolContext, path: &Path, content: &[u8]) -> Option<String> {
    let (root, path) = (context.root.clone(), path.to_owned());
    let code = std::str::from_utf8(content).ok()?.to_owned();
    let copies = tokio::task::spawn_blocking(move || Copies::of(&root, &path, &code));
    let copies = copies.await.expect("looking for copies does not panic")?;
    let Copies { names, from, call } = copies;
    Some(format!(
        "\n[This file is right. But {from} still has the same code: {names}. If you are moving it, take it out \
         of {from} next: {call}. That also adds what both files need, and corrects all imports.]\n"
    ))
}

/// The step that is left for a file that already is as the model wants it, if it is one half of a move.
pub fn next_step(context: &ToolContext, path: &Path) -> Option<String> {
    let is_new = context.made.lock().unwrap().contains(path);
    let code = is_new.then(|| std::fs::read_to_string(path).ok())??;
    let Copies { names, from, call } = Copies::of(&context.root, path, &code)?;
    Some(format!(
        " What is left is in {from}, which still has {names}. If you are moving it, {call} now."
    ))
}

/// The code that is still there twice, because the model wrote a copy of it into a new file.
pub fn left(context: &ToolContext) -> Option<String> {
    let mut made: Vec<_> = context.made.lock().unwrap().iter().cloned().collect();
    made.sort();
    let left = made.iter().filter_map(|path| {
        let code = std::fs::read_to_string(path).ok()?;
        let Copies { names, from, call } = Copies::of(&context.root, path, &code)?;
        let to = paths::display(&context.root, path);
        Some(format!(
            "{names}: in {to}, and still in {from}. To move it, {call}."
        ))
    });
    let left: Vec<String> = left.collect();
    (!left.is_empty()).then(|| left.join("\n"))
}

struct Copies {
    names: String,
    from: String,
    /// What to do to have it only in the new file.
    call: String,
}

impl Copies {
    fn of(root: &Path, path: &Path, code: &str) -> Option<Self> {
        if !path.starts_with(root) {
            return None;
        }
        let (from, names) = imports::copies(root, path, &code.replace("\r\n", "\n"))?;
        let (from, to) = (paths::display(root, &from), paths::display(root, path));
        let input = json!({"names": names, "from": from, "to": to});
        Some(Self {
            names: names.join(", "),
            from,
            call: format!("call move_code with {input}"),
        })
    }
}

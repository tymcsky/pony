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
    let Copies {
        names, from, call, ..
    } = &copies;
    let lacks = match copies.lacking.is_empty() {
        true => String::new(),
        false => format!(
            ". It brings {} along, which this file needs too",
            copies.lacking.join(", ")
        ),
    };
    Some(format!(
        "\n[This is the right file for it. But {from} still has the same code: {names}. If you are moving it, \
         take it out of {from} next: {call}. That also corrects all imports{lacks}.]\n"
    ))
}

/// Whether a file with this content is one half of a move. It then may lack what the other half still has.
pub fn is_half(context: &ToolContext, path: &Path, content: &[u8]) -> bool {
    let code = std::str::from_utf8(content);
    code.is_ok_and(|code| Copies::of(&context.root, path, code).is_some())
}

/// The step that is left for a file that already is as the model wants it, if it is one half of a move.
pub fn next_step(context: &ToolContext, path: &Path) -> Option<String> {
    let is_new = context.made.lock().unwrap().contains(path);
    let code = is_new.then(|| std::fs::read_to_string(path).ok())??;
    let Copies {
        names, from, call, ..
    } = Copies::of(&context.root, path, &code)?;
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
        let Copies {
            names, from, call, ..
        } = Copies::of(&context.root, path, &code)?;
        let to = paths::display(&context.root, path);
        Some(format!(
            "{names}: in {to}, and still in {from}. To move it, {call}."
        ))
    });
    let left: Vec<String> = left.collect();
    (!left.is_empty()).then(|| left.join("\n"))
}

/// What the code uses and `from` has only for itself. What it exports can be imported, and may well stay.
fn kept_back(from: &Path, path: &Path, code: &str) -> Vec<String> {
    let theirs = std::fs::read(from).unwrap_or_default();
    let exported = imports::made(from, &theirs);
    if exported.is_empty() {
        return Vec::new();
    }
    let defined = imports::defined_in(from, &theirs);
    let is_kept = |name: &String| {
        !exported.contains(name) && defined.iter().any(|(defined, _)| defined == name)
    };
    let unknown = imports::unknown(path, code.as_bytes());
    unknown.into_iter().filter(is_kept).collect()
}

struct Copies {
    names: String,
    from: String,
    /// What the copy uses and the old file has only for itself.
    lacking: Vec<String>,
    /// What to do to have it only in the new file.
    call: String,
}

impl Copies {
    fn of(root: &Path, path: &Path, code: &str) -> Option<Self> {
        if !path.starts_with(root) {
            return None;
        }
        let code = code.replace("\r\n", "\n");
        let (from, mut names) = imports::copies(root, path, &code)?;
        let lacking = kept_back(&from, path, &code);
        let copied = names.join(", ");
        names.extend(lacking.iter().cloned());
        let (from, to) = (paths::display(root, &from), paths::display(root, path));
        let input = json!({"names": names, "from": from, "to": to});
        Some(Self {
            names: copied,
            from,
            lacking,
            call: format!("call move_code with {input}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use crate::{edit::WriteFile, relocate::MoveCode, testing::Project};

    const SHOP: &str = "\
let discounts = 0;

export function price(net) {
  return round(net * 1.2);
}

export function discounted(net) {
  discounts++;
  return price(net * 0.9);
}

function round(value) {
  return Math.round(value * 100) / 100;
}

export class Cart {
  total = (net) => round(price(net));
}
";

    #[tokio::test]
    async fn the_step_after_a_copy_brings_what_it_lacks() {
        let project = Project::new(&[("shop.js", SHOP)]);
        let (_, rest) = SHOP.split_once("\n\n").unwrap();
        let (copy, _) = rest.split_once("\nfunction round").unwrap();
        let input = json!({"path": "price.js", "content": copy});
        let written = project.call(&WriteFile, input).await.text;
        // One step only: an import of the missing names would lead away from the move.
        assert!(!written.contains("an import is missing"), "{written}");
        let (_, call) = written.split_once("move_code with ").unwrap();
        let (call, note) = call.split_once(". That").unwrap();
        assert!(note.contains("discounts, round along"), "{note}");
        let call: Value = serde_json::from_str(call).unwrap();
        let output = project.call(&MoveCode, call).await;
        assert!(!output.is_error, "{}", output.text);
        let shop = project.text("shop.js");
        assert!(
            shop.contains("import { price, round } from") && !shop.contains("function"),
            "{shop}"
        );
        assert!(project.text("price.js").contains("let discounts = 0;"));
        assert_eq!(project.context.mistakes(), None);
    }

    #[tokio::test]
    async fn what_the_old_file_exports_may_stay() {
        let project = Project::new(&[("shop.js", SHOP)]);
        let (_, cart) = SHOP.split_once("export class").unwrap();
        let input = json!({"path": "cart.js", "content": format!("export class{cart}")});
        let written = project.call(&WriteFile, input).await.text;
        assert!(written.contains(r#""names":["Cart","round"]"#), "{written}");
    }
}

//! Says how a file can still hand out what a change moved from it to another file. For JavaScript and TypeScript.

use std::{collections::BTreeMap, path::Path};

use super::{exports::Exports, script};

/// `None` if the file still exports all that it did, or no other file has what is gone.
pub fn note(root: &Path, path: &Path, before: &[u8], after: &[u8]) -> Option<String> {
    if !script::is_script(path) || !path.starts_with(root) {
        return None;
    }
    let left = match after.trim_ascii().is_empty() {
        true => Exports::default(),
        false => Exports::in_text(path, after)?,
    };
    let mut moved: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for name in Exports::in_text(path, before)?.into_own() {
        if left.has(&name) {
            continue;
        }
        if let Some(file) = script::file_with(root, path, &name) {
            moved.entry(file).or_default().push(name);
        }
    }
    let lines = moved.iter().filter_map(|(file, names)| {
        let source = script::source_like(root, path, &root.join(file), None)?;
        Some(format!(
            "export {{ {} }} from \"{source}\";\n",
            names.join(", ")
        ))
    });
    let lines: String = lines.collect();
    let name = path.file_name()?.to_string_lossy();
    (!lines.is_empty()).then(|| {
        format!(
            "[{name} exported this before, and now another file has it. If others should still get it from \
             {name}, add these lines to it next:]\n{lines}"
        )
    })
}

#[cfg(test)]
mod tests {
    use super::{super::testing::project, *};

    const PRICE: (&str, &str) = (
        "src/price.js",
        "export const price = 1;\nexport const tax = 2;\n",
    );
    const SHOP: &str =
        "export const price = 1;\nexport const tax = 2;\nexport class Cart {}\nconst own = 3;\n";

    fn note_for(after: &str) -> Option<String> {
        let dir = project(&[PRICE, ("src/shop.js", after)]);
        let path = dir.path().join("src/shop.js");
        note(dir.path(), &path, SHOP.as_bytes(), after.as_bytes())
    }

    #[test]
    fn what_another_file_has_now_can_be_passed_on() {
        let line = "export { price, tax } from \"./price.js\";\n";
        for after in ["", "export class Cart {}\n", "export {};\n"] {
            let note = note_for(after).unwrap();
            assert!(note.ends_with(&format!(":]\n{line}")), "{note}");
        }
    }

    #[test]
    fn nothing_is_said_if_it_is_still_there_or_nowhere() {
        for after in [
            SHOP,
            "export { price, tax } from './price.js';\n",
            "export const price = 1, tax = 2;\n",
            "export * from './price.js';\n",
        ] {
            assert_eq!(note_for(after), None, "{after}");
        }
    }
}

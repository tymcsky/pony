//! Takes out imports of a file from the file itself. A small model that splits a file mixes up which of the two
//! needs an import, and the program would not start with a name that is there twice.

use std::path::Path;

use super::{
    Correction, defined_in,
    exports::{children, quoted},
    script,
};
use crate::syntax;

/// The content without the imports that only bring what the file has anyway. `None` if there are none.
pub fn correct(
    root: &Path,
    path: &Path,
    content: &[u8],
    _is_sure: &dyn Fn(&Path) -> bool,
) -> Option<Correction> {
    if !script::is_script(path) {
        return None;
    }
    let (tree, code) = syntax::parse(path, content)?;
    if tree.root_node().has_error() {
        return None;
    }
    let defined = defined_in(path, content);
    let is_defined = |name: &String| defined.iter().any(|(own, _)| own == name);
    let mut kept = code.to_owned();
    let mut taken_out = Vec::new();
    // From the end, so that the places before stay right.
    for statement in children(tree.root_node()).into_iter().rev() {
        let source = statement.child_by_field_name("source");
        let Some(source) = source.filter(|_| statement.kind() == "import_statement") else {
            continue;
        };
        if !is_itself(root, path, &quoted(source, code)) {
            continue;
        }
        let line = &code[statement.byte_range()];
        let names = script::names(statement, code);
        // With another name, it is no second definition.
        let is_renamed = line.split_whitespace().any(|word| word == "as");
        if names.is_empty() || is_renamed || !names.iter().all(is_defined) {
            continue;
        }
        let end = statement.end_byte();
        let rest = &code[end..];
        let line_end = rest.len() - rest.trim_start_matches([' ', '\t', '\r']).len();
        let has_line_end = rest[line_end..].starts_with('\n');
        let end = end + if has_line_end { line_end + 1 } else { 0 };
        kept.replace_range(statement.start_byte()..end, "");
        taken_out.push(line.to_owned());
    }
    taken_out.reverse();
    (!taken_out.is_empty()).then(|| Correction {
        content: kept.into_bytes(),
        note: format!(
            "[A file cannot import what it defines itself, so Pony took this out: {} \
             Leave it like this, and go on.]\n",
            taken_out.join(" ")
        ),
    })
}

/// Whether an import in this file leads to the file itself, which may not be written yet.
pub fn is_itself(root: &Path, path: &Path, source: &str) -> bool {
    let target = path
        .parent()
        .filter(|_| source.starts_with('.'))
        .and_then(|folder| script::below(root, folder, source));
    target
        .is_some_and(|target| target == path || script::candidates(&target).contains(&path.into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::imports::testing::project;

    fn corrected(code: &str) -> Option<String> {
        let folder = project(&[]);
        let path = folder.path().join("shop.js");
        let correction = correct(folder.path(), &path, code.as_bytes(), &|_| false)?;
        Some(String::from_utf8(correction.content).unwrap())
    }

    const OWN: &str = "export function price() {}\nfunction round() {}\n";

    #[test]
    fn an_import_of_the_file_itself_goes() {
        let code = format!(
            "import {{ round }} from \"./shop.js\";\nimport {{ price }} from './shop.js'; \n\n{OWN}"
        );
        assert_eq!(corrected(&code), Some(format!("\n{OWN}")));
    }

    #[test]
    fn what_would_be_missing_or_has_another_name_stays() {
        for line in [
            "import { gone } from './shop.js';",
            "import * as shop from './shop.js';",
            "import { price as cost } from './shop.js';",
            "import { price } from './other.js';",
            "export { price } from './shop.js';",
        ] {
            assert_eq!(corrected(&format!("{line}\n{OWN}")), None, "{line}");
        }
    }
}

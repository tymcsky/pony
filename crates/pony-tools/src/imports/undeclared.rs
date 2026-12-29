//! Finds names in modules of JavaScript that get a value, but were never declared. The program stops there with
//! `ReferenceError: s is not defined`, and only once it gets to that line.

use std::path::Path;

use tree_sitter::Node;

use super::{built_in, exports::text, unimported};
use crate::syntax;

const MAX_NAMES: usize = 5;

pub fn errors(_: &Path, path: &Path, content: &[u8]) -> Vec<String> {
    // TypeScript can describe names of other files in ways that are not seen here.
    let ending = path.extension().unwrap_or_default();
    if !["js", "jsx", "mjs"].iter().any(|known| ending == *known) {
        return Vec::new();
    }
    find(path, content).unwrap_or_default()
}

/// `None` if the file cannot be read, or is no module.
fn find(path: &Path, content: &[u8]) -> Option<Vec<String>> {
    let assigned = unimported::only_assigned(path, content)?;
    let (tree, code) = syntax::parse(path, content)?;
    let known = |name: &str| built_in::IN_SCRIPTS.split_whitespace().any(|n| n == name);
    let names = assigned.iter().filter(|name| !known(name)).take(MAX_NAMES);
    let errors = names.filter_map(|name| {
        let line = first_line(tree.root_node(), code, name)?;
        Some(format!(
            "Line {line}: {name} gets a value here, but nothing in this file declares it. Add `let {name};` where it \
             belongs."
        ))
    });
    Some(errors.collect())
}

/// The first line, counted from 1, in which `name` gets a value.
fn first_line(root: Node, code: &str, name: &str) -> Option<usize> {
    let mut left = vec![root];
    while let Some(node) = left.pop() {
        let target = node.child_by_field_name("left");
        if node.kind() == "assignment_expression" && target.is_some_and(|t| text(t, code) == name) {
            return Some(node.start_position().row + 1);
        }
        let mut cursor = node.walk();
        let children: Vec<_> = node.children(&mut cursor).collect();
        left.extend(children.into_iter().rev());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(name: &str, code: &str) -> Vec<String> {
        errors(
            Path::new("/p"),
            &Path::new("/p").join(name),
            code.as_bytes(),
        )
    }

    #[test]
    fn a_name_that_only_gets_a_value_is_found() {
        let code =
            "export function f(a) {\n  let h;\n  h = a;\n  s = a;\n  s = 2;\n  return h;\n}\n";
        let errors = found("a.mjs", code);
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(
            errors[0].starts_with("Line 4: s gets a value"),
            "{errors:?}"
        );
    }

    #[test]
    fn other_values_are_fine() {
        for code in [
            // Declared in all kinds of ways.
            "export let a;\na = 1;\n",
            "export function f(a, { b }, [c], ...d) { a = b = c = d = 1; }\n",
            "export var i;\nfor (i = 0; i < 3; i++) {}\n",
            "export const f = () => { for (let i of []) i = 1; try {} catch (e) { e = 1; } };\n",
            // Not a name of its own.
            "export const o = {};\no.a = 1;\no['b'] = 2;\n",
            // The browser has it.
            "export {};\nlocation = '/';\n",
            // An older script shares its names with others.
            "s = 1;\n",
        ] {
            assert_eq!(found("a.mjs", code), [""; 0], "{code}");
        }
        assert_eq!(found("a.cjs", "s = 1;\n"), [""; 0]);
    }
}

//! The names that code needs from its file or from somewhere else.

use std::{collections::BTreeSet, path::Path};

use super::{exports::text, scopes::Scopes};
use crate::syntax;

/// The names that code mentions, apart from those of members, those in imports, and local ones.
pub fn by(path: &Path, code: &str) -> BTreeSet<String> {
    outside(path, code, &[])
}

/// The names that a script needs while it is loaded, and not only when one of its functions is called.
pub fn at_load(path: &Path, code: &str) -> BTreeSet<String> {
    let later = [
        "function_declaration",
        "generator_function_declaration",
        "function_expression",
        "arrow_function",
        "method_definition",
        "type_annotation",
        "type_arguments",
        "interface_declaration",
        "type_alias_declaration",
    ];
    outside(path, code, &later)
}

/// The names that are mentioned, but not only in nodes of these kinds.
fn outside(path: &Path, code: &str, kinds: &[&str]) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return names;
    };
    let scopes = Scopes::of(tree.root_node(), code);
    let mut left = vec![tree.root_node()];
    while let Some(node) = left.pop() {
        let is_import = node.kind().starts_with("import")
            || (node.kind() == "export_statement" && node.child_by_field_name("source").is_some());
        if is_import || kinds.contains(&node.kind()) {
            continue;
        }
        let mut cursor = node.walk();
        let mut goes_on = cursor.goto_first_child();
        while goes_on {
            let child = cursor.node();
            let is_member = matches!(
                (node.kind(), cursor.field_name()),
                ("attribute", Some("attribute")) | ("keyword_argument", Some("name"))
            );
            match child.kind() {
                _ if is_member => {}
                "identifier" | "type_identifier" | "shorthand_property_identifier" => {
                    let name = text(child, code);
                    if !scopes.is_local(name, child.start_byte()) {
                        names.insert(name.to_owned());
                    }
                }
                _ => left.push(child),
            }
            goes_on = cursor.goto_next_sibling();
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_free_names_are_mentioned() {
        let names = by(
            Path::new("a.js"),
            "import { a } from './x.js';\nb.c({ d, e: f });\n",
        );
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["b", "d", "f"]);
        let names = by(Path::new("a.py"), "from x import a\nb.c(d=e)\n");
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["b", "e"]);
        let names = by(
            Path::new("a.py"),
            "def f(a=a, b=1):\n    return a, b, c\nd = lambda e, g=g: e + g\n",
        );
        assert_eq!(
            names.into_iter().collect::<Vec<_>>(),
            ["a", "c", "d", "f", "g"]
        );
    }
}

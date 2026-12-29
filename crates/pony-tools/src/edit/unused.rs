//! Names what a file still defines or imports, but no longer uses since an edit. A small model that writes a
//! function again often leaves out a part, such as the currency behind a price, and this is what shows it.

use std::{collections::HashMap, path::Path};

use tree_sitter::Node;

use crate::syntax;

/// With more, the change took a whole part out on purpose.
const MAX_NAMES: usize = 3;

/// `None` if each name is still used, or was not used before.
pub fn note(path: &Path, before: &[u8], after: &[u8]) -> Option<String> {
    let (tree, after) = syntax::parse(path, after)?;
    let (tree_before, before) = syntax::parse(path, before)?;
    if tree.root_node().has_error() {
        return None;
    }
    let (names, names_before) = (
        Names::of(tree.root_node(), after),
        Names::of(tree_before.root_node(), before),
    );
    let count = |names: &Names, name: &str| names.places.get(name).copied().unwrap_or_default();
    let mut unused = names.defined.clone();
    unused.retain(|(name, _)| count(&names, name) == 1 && count(&names_before, name) > 1);
    if unused.is_empty() || unused.len() > MAX_NAMES {
        return None;
    }
    let it = if unused.len() == 1 { "it" } else { "them" };
    let unused = unused
        .iter()
        .map(|(name, line)| format!("{name} from line {line}"));
    let unused = unused.collect::<Vec<_>>().join(" and ");
    Some(format!(
        "[Since this change, nothing in this file uses {unused} any more. If the code still needs {it}, put that \
         back.]\n"
    ))
}

#[derive(Default)]
struct Names<'a> {
    /// How often each name is there.
    places: HashMap<&'a str, usize>,
    /// Those that are only for this file, with the lines that define them.
    defined: Vec<(&'a str, usize)>,
}

impl<'a> Names<'a> {
    fn of(node: Node, text: &'a str) -> Self {
        let mut names = Names::default();
        names.collect(node, text, 0);
        names
    }

    fn collect(&mut self, node: Node, text: &'a str, depth: usize) {
        if depth == syntax::MAX_DEPTH {
            return;
        }
        // The name of a property is another one, also if it is the same word.
        if node.kind().ends_with("identifier") && node.kind() != "property_identifier" {
            *self.places.entry(&text[node.byte_range()]).or_default() += 1;
        }
        if let Some(name) = defined(node).filter(|_| !is_exported(node)) {
            let line = name.start_position().row + 1;
            self.defined.push((&text[name.byte_range()], line));
        }
        let mut cursor = node.walk();
        for child in node.named_children(&mut cursor) {
            self.collect(child, text, depth + 1);
        }
    }
}

/// What is exported can have its use elsewhere.
fn is_exported(node: Node) -> bool {
    let around = [node.parent(), node.parent().and_then(|node| node.parent())];
    let mut around = around.iter().flatten();
    around.any(|node| node.kind() == "export_statement")
}

/// The name that a part of JavaScript, TypeScript or Python defines. The compilers of other languages say this.
fn defined(node: Node) -> Option<Node> {
    let name = match node.kind() {
        "variable_declarator" | "function_declaration" => node.child_by_field_name("name"),
        "import_specifier" | "aliased_import" => node
            .child_by_field_name("alias")
            .or_else(|| node.child_by_field_name("name")),
        "assignment" => node.child_by_field_name("left"),
        "dotted_name" if node.parent()?.kind().starts_with("import") => node.named_child(0),
        _ => None,
    };
    name.filter(|name| name.kind() == "identifier")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &str, before: &str, after: &str) -> String {
        super::note(Path::new(name), before.as_bytes(), after.as_bytes()).unwrap_or_default()
    }

    #[test]
    fn a_name_that_an_edit_left_without_use_is_named() {
        let head = "import { round } from './round.js';\nvar unit = 'EUR';\nlet other = 1;\n";
        let before = format!("{head}export const show = (x) => round(x) + unit;\n");
        let after = format!("{head}export const show = (x) => round(x);\n");
        let text = note("a.js", &before, &after);
        assert!(text.contains("uses unit from line 2 any more"), "{text}");
        let after = format!("{head}export const show = (x) => x;\n");
        let text = note("a.js", &before, &after);
        assert!(text.contains("round from line 1 and unit from"), "{text}");

        let head = "import json\nfrom os import path\nUNIT = 'EUR'\n";
        let before = format!("{head}print(json, path, UNIT)\n");
        let text = note("a.py", &before, &format!("{head}print(json)\n"));
        assert!(
            text.contains("path from line 2 and UNIT from line 3"),
            "{text}"
        );
    }

    #[test]
    fn what_others_can_use_or_nobody_used_is_left_alone() {
        let before = "export const unit = 1;\nlet other = 1;\nf(unit);\n";
        assert_eq!(
            note("a.js", before, "export const unit = 1;\nlet other = 1;\n"),
            ""
        );
        // Without the definition there is nothing left over.
        assert_eq!(note("a.js", "let a = 1;\nf(a);\n", "f(1);\n"), "");
    }
}

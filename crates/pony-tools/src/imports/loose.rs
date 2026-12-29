//! Names that a file makes at its top level without a function, a class or a plain assignment, such as an import
//! in a `try`. They are no parts that can move alone.

use std::{collections::BTreeSet, ops::Range, path::Path};

use tree_sitter::Node;

use super::{bindings, exports::children, exports::text, pieces, script};
use crate::syntax;

pub struct Loose {
    pub names: BTreeSet<String>,
    /// Whether it only decides what to import, so that another file can do the same.
    pub is_import: bool,
    pub at: Range<usize>,
}

pub fn of(path: &Path, code: &str) -> Vec<Loose> {
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return Vec::new();
    };
    let is_script = script::is_script(path);
    let statements = children(tree.root_node()).into_iter();
    let loose = statements.filter_map(|statement| {
        let is_own_kind = statement.kind().starts_with("import")
            || statement.child_by_field_name("source").is_some()
            || pieces::names(statement, code, is_script).is_some();
        if is_own_kind {
            return None;
        }
        let mut found = Found::default();
        found.read(statement, code);
        (!found.names.is_empty()).then(|| Loose {
            names: found.names,
            is_import: found.has_import && !found.has_definition,
            at: statement.byte_range(),
        })
    });
    loose.collect()
}

#[derive(Default)]
struct Found {
    names: BTreeSet<String>,
    has_import: bool,
    has_definition: bool,
}

impl Found {
    fn read(&mut self, statement: Node, code: &str) {
        let mut left = vec![statement];
        while let Some(node) = left.pop() {
            let field = |name| node.child_by_field_name(name);
            match node.kind() {
                "import_statement" | "import_from_statement" => {
                    self.has_import = true;
                    let made = bindings::in_python(node, code).into_iter();
                    self.names.extend(made.map(|binding| binding.local));
                }
                "function_definition"
                | "class_definition"
                | "function_declaration"
                | "class_declaration" => {
                    self.has_definition = true;
                    self.put(field("name"), code);
                }
                "assignment" | "for_statement" => {
                    self.put(field("left"), code);
                    left.extend(field("body"));
                }
                "variable_declarator" => self.put(field("name"), code),
                "as_pattern_target" => self.put(Some(node), code),
                // What is made in there stays in there.
                "arrow_function" | "function_expression" | "lambda" | "statement_block" => {}
                _ => left.extend(children(node)),
            }
        }
    }

    fn put(&mut self, target: Option<Node>, code: &str) {
        let mut left: Vec<Node> = target.into_iter().collect();
        while let Some(node) = left.pop() {
            match node.kind() {
                "identifier" | "shorthand_property_identifier_pattern" => {
                    self.names.insert(text(node, code).to_owned());
                }
                // `a.b = 1` and `a[b] = 1` make no name.
                "attribute" | "subscript" => {}
                _ => left.extend(children(node)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_other_statements_are_known() {
        let code = "import os\nA = 1\nB, C = 1, 2\ntry:\n    import ssl\nexcept ImportError:\n    ssl = None\n\
                    if os.name:\n    def run(): x = 1\nos.x = 1\n";
        let found = of(Path::new("a.py"), code);
        let names: Vec<(Vec<&str>, bool)> = found
            .iter()
            .map(|loose| (loose.names.iter().map(|n| &**n).collect(), loose.is_import))
            .collect();
        assert_eq!(
            names,
            [
                (vec!["B", "C"], false),
                (vec!["ssl"], true),
                (vec!["run"], false)
            ]
        );
        let code = "const { a, b: [c] } = f();\nconst d = 1;\nif (d) { const e = 1; }\n";
        let found = of(Path::new("a.js"), code);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].names, ["a", "c"].map(String::from).into());
    }
}

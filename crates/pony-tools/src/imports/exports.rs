//! What a file of JavaScript or TypeScript exports.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use tree_sitter::Node;

use super::listed;
use crate::syntax;

/// The names that a file exports. The default export is called "default".
#[derive(Default)]
pub struct Exports(BTreeSet<String>);

impl Exports {
    /// `None` if that cannot be known without running it.
    pub fn of(path: &Path) -> Option<Self> {
        if path.metadata().ok()?.len() > syntax::MAX_BYTES as u64 {
            return None;
        }
        let content = std::fs::read(path).ok()?;
        let (tree, code) = syntax::parse(path, &content)?;
        if tree.root_node().has_error() {
            return None;
        }
        let mut names = BTreeSet::new();
        let mut is_module = false;
        for statement in children(tree.root_node()) {
            match statement.kind() {
                "export_statement" => {
                    is_module = true;
                    names.extend(exported(statement, code)?);
                }
                "import_statement" => is_module = true,
                _ => {}
            }
        }
        // Older code hands out its parts while it runs.
        is_module.then_some(Self(names))
    }

    /// What several files export together. `None` if that is not known of one of them, or if there is none.
    pub fn of_any(paths: &[PathBuf]) -> Option<Self> {
        let mut all = Self::default();
        for path in paths {
            all.0.extend(Self::of(path)?.0);
        }
        (!paths.is_empty()).then_some(all)
    }

    pub fn has(&self, name: &str) -> bool {
        self.0.contains(name)
    }

    pub fn list(&self) -> Option<String> {
        listed(self.0.iter())
    }
}

/// The names of one export. `None` if they are not in the text, as in `export *`.
fn exported(statement: Node, code: &str) -> Option<Vec<String>> {
    if let Some(declaration) = statement.child_by_field_name("declaration")
        && !has_word(statement, "default")
    {
        return declared(declaration, code);
    }
    if has_word(statement, "default") {
        return Some(vec!["default".to_owned()]);
    }
    let clause = children(statement)
        .into_iter()
        .find(|part| part.kind() == "export_clause")?;
    let names = children(clause).into_iter().filter_map(|part| {
        let name = part.child_by_field_name("alias");
        name.or_else(|| part.child_by_field_name("name"))
    });
    Some(names.map(|name| text(name, code).to_owned()).collect())
}

fn declared(declaration: Node, code: &str) -> Option<Vec<String>> {
    if let Some(name) = declaration.child_by_field_name("name") {
        return Some(vec![text(name, code).to_owned()]);
    }
    if !matches!(
        declaration.kind(),
        "lexical_declaration" | "variable_declaration"
    ) {
        return None;
    }
    let variables = children(declaration).into_iter();
    variables
        .filter(|part| part.kind() == "variable_declarator")
        .map(|part| {
            let name = part.child_by_field_name("name")?;
            (name.kind() == "identifier").then(|| text(name, code).to_owned())
        })
        .collect()
}

/// Whether a word of the language stands directly in the statement.
fn has_word(statement: Node, word: &str) -> bool {
    let mut cursor = statement.walk();
    statement
        .children(&mut cursor)
        .any(|part| part.kind() == word)
}

/// The parts of the code below a node, without brackets and commas.
pub fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor).collect()
}

pub fn text<'a>(node: Node, code: &'a str) -> &'a str {
    &code[node.byte_range()]
}

/// The text of a string, without its quotes.
pub fn quoted(node: Node, code: &str) -> String {
    text(node, code).trim_matches(['"', '\'']).to_owned()
}

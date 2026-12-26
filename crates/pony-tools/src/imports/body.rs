//! Finds a function of a file: where it begins its work, and what its values are called.

use std::path::Path;

use tree_sitter::Node;

use super::{
    exports::{children, text},
    pieces::inner,
};
use crate::syntax;

/// A place in a file.
pub struct Start {
    /// Counted from 1.
    pub line: usize,
    /// Counted from 0, in the units of JavaScript.
    pub column: usize,
}

/// The first statement of a function at the top level of a file.
pub fn start_of(path: &Path, content: &[u8], name: &str) -> Option<Start> {
    let (tree, code) = syntax::parse(path, content)?;
    let body = function(tree.root_node(), code, name)?.child_by_field_name("body")?;
    let start = match body.kind() {
        "statement_block" | "block" => children(body).into_iter().find(|part| does_work(*part))?,
        _ => body,
    };
    let line_start = code[..start.start_byte()]
        .rfind('\n')
        .map_or(0, |at| at + 1);
    Some(Start {
        line: start.start_position().row + 1,
        column: code[line_start..start.start_byte()].encode_utf16().count(),
    })
}

/// The name of a value that a function at the top level of a file gets, counted from 0.
pub fn parameter(path: &Path, content: &[u8], name: &str, index: usize) -> Option<String> {
    let (tree, code) = syntax::parse(path, content)?;
    let list = function(tree.root_node(), code, name)?.child_by_field_name("parameters")?;
    let mut all = children(list)
        .into_iter()
        .filter(|part| part.kind() != "comment");
    let written = text(all.nth(index)?, code);
    // A type or a value can stand behind it.
    let end = written.find(|c: char| !c.is_alphanumeric() && !"_$".contains(c));
    let name = &written[..end.unwrap_or(written.len())];
    (!name.is_empty()).then(|| name.to_owned())
}

fn function<'a>(root: Node<'a>, code: &str, name: &str) -> Option<Node<'a>> {
    let statements = children(root).into_iter().map(inner);
    let function = statements
        .flat_map(|statement| match statement.kind() {
            "lexical_declaration" | "variable_declaration" => children(statement),
            _ => vec![statement],
        })
        .find(|part| {
            let its_name = part.child_by_field_name("name");
            its_name.is_some_and(|its_name| text(its_name, code) == name)
        })?;
    Some(function.child_by_field_name("value").unwrap_or(function))
}

/// Functions inside of this one run later, and comments never.
fn does_work(part: Node) -> bool {
    let is_text = |part: Node| part.child(0).is_some_and(|part| part.kind() == "string");
    match part.kind() {
        "comment" | "function_declaration" | "function_definition" | "class_definition" => false,
        "expression_statement" => !is_text(part),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_statement_is_found() {
        let start = |file: &str, code: &str, name: &str| {
            let start = start_of(Path::new(file), code.as_bytes(), name)?;
            Some((start.line, start.column))
        };
        let script = "export function a(b) {\n  // Why\n  'use strict';\n  function c() {}\n  return c(b);\n}\n\
                      export const d = (e) => '€' + e, f = function () { return 1; };\nlet g;\nclass H { i() {} }\n";
        assert_eq!(start("a.js", script, "a"), Some((5, 2)));
        assert_eq!(start("a.js", script, "d"), Some((7, 24)));
        assert_eq!(start("a.js", script, "f"), Some((7, 51)));
        for name in ["g", "i", "z"] {
            assert_eq!(start("a.js", script, name), None);
        }
        let second = |file: &str, code: &str| parameter(Path::new(file), code.as_bytes(), "a", 1);
        assert_eq!(second("a.js", "const a = (b, c = 1) => b;\n").unwrap(), "c");
        assert_eq!(
            second("a.ts", "export function a(b: string, c?: Kind) {}\n").unwrap(),
            "c"
        );
        assert_eq!(
            second("a.py", "def a(b, c: str = 'd'):\n    pass\n").unwrap(),
            "c"
        );
        assert_eq!(second("a.js", "function a(b) {}\n"), None);
        assert_eq!(second("a.js", "function a(b, { c }) {}\n"), None);
        let python = "@cached\ndef a(b):\n    \"\"\"Adds.\"\"\"\n    return b\n";
        assert_eq!(start("a.py", python, "a"), Some((4, 4)));
    }
}

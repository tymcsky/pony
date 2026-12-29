//! Names a parameter that a function gets and does not use. A small model that had to add a case for one language
//! changed the price for all of them, and only `language` without a use showed that.

use std::path::Path;

use tree_sitter::Node;

use crate::syntax;

/// Others call a function with these, whether it needs them or not.
const EXPECTED: [&str; 6] = ["next", "done", "event", "e", "args", "kwargs"];

/// Only functions that are new or different in `after` count.
pub fn note(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<String> {
    let before = std::str::from_utf8(before.unwrap_or_default()).ok()?;
    let (tree, after) = syntax::parse(path, after)?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut cursor = tree.walk();
    let statements = tree.root_node().named_children(&mut cursor);
    let mut functions = statements.filter_map(|statement| function(statement, after));
    let (name, parameter) = functions.find_map(|function| {
        let is_same = before.contains(&after[function.node.byte_range()]);
        let parameter = function.ignored(after).filter(|_| !is_same)?;
        Some((function.name, parameter))
    })?;
    Some(format!(
        "[{name} gets {parameter}, but does not use it, so another {parameter} changes nothing. Correct that \
         if it is not meant.]\n"
    ))
}

struct Function<'a> {
    name: &'a str,
    node: Node<'a>,
}

/// The function that a statement at the top of a file defines. Methods and functions inside of others often have
/// to take what somebody gives them.
fn function<'a>(statement: Node<'a>, text: &'a str) -> Option<Function<'a>> {
    match statement.kind() {
        "function_declaration" | "function_definition" => Some(Function {
            name: &text[statement.child_by_field_name("name")?.byte_range()],
            node: statement,
        }),
        "export_statement" => function(statement.child_by_field_name("declaration")?, text),
        "lexical_declaration" => {
            let variable = statement.named_child(0)?;
            let value = variable.child_by_field_name("value")?;
            (value.kind() == "arrow_function").then_some(Function {
                name: &text[variable.child_by_field_name("name")?.byte_range()],
                node: value,
            })
        }
        _ => None,
    }
}

impl Function<'_> {
    /// The last parameter, if nothing in the function has its name. One before it may only hold its place.
    fn ignored<'a>(&self, text: &'a str) -> Option<&'a str> {
        let parameters = self.node.child_by_field_name("parameters")?;
        let last = u32::try_from(parameters.named_child_count()).ok()?;
        let mut last = parameters.named_child(last.checked_sub(1)?)?;
        // Around it can be a type or a default value.
        while last.kind() != "identifier" {
            let inner = ["pattern", "left", "name"];
            let inner = inner.iter().find_map(|name| last.child_by_field_name(name));
            last = inner.or_else(|| {
                last.named_child(0)
                    .filter(|_| last.kind() == "typed_parameter")
            })?;
        }
        let name = &text[last.byte_range()];
        if name.starts_with('_') || EXPECTED.contains(&name) {
            return None;
        }
        let body = self.node.child_by_field_name("body")?;
        let body = &text[body.byte_range()];
        // Such a body is only a place for one, or uses all that it gets at once.
        let is_open = [
            "arguments",
            "pass",
            "...",
            "NotImplemented",
            "locals()",
            "not implemented",
        ]
        .iter()
        .any(|sign| body.contains(sign));
        // In a template or a text for the program, the name can stand in quotes.
        (!is_open && !crate::word::has(body, name)).then_some(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(name: &str, before: &str, after: &str) -> String {
        super::note(Path::new(name), Some(before.as_bytes()), after.as_bytes()).unwrap_or_default()
    }

    #[test]
    fn a_parameter_without_a_use_is_named() {
        for (name, code) in [
            (
                "a.js",
                "export function price(value, language) {\n  return value + 1;\n}\n",
            ),
            (
                "a.ts",
                "const price = (value: number, language: string = 'en') => value;\n",
            ),
            (
                "a.py",
                "def price(value, language: str = 'en'):\n    return value\n",
            ),
            (
                "a.py",
                "def price(value, language=None):\n    return value\n",
            ),
        ] {
            let text = note(name, "", code);
            assert!(
                text.contains("price gets language, but does not use it"),
                "{code}{text}"
            );
            // It was like this before.
            assert_eq!(note(name, code, &format!("{code}\n")), "", "{code}");
        }
    }

    #[test]
    fn what_can_be_meant_is_left_alone() {
        for (name, code) in [
            ("a.js", "function f(a, b) {\n  return b;\n}\n"),
            ("a.js", "function f(a, b) {\n  return `${b}`;\n}\n"),
            ("a.js", "function f(a, _b) {\n  return a;\n}\n"),
            (
                "a.js",
                "app.use((error, request, response, next) => { response.end(); });\n",
            ),
            ("a.js", "function f(a, { b }) {\n  return a;\n}\n"),
            ("a.js", "function f() {\n  return 1;\n}\n"),
            ("a.py", "def f(a, *args):\n    return a\n"),
            ("a.py", "def f(a, b):\n    raise NotImplementedError\n"),
            ("a.py", "class A:\n    def f(self, b):\n        return 1\n"),
        ] {
            assert_eq!(note(name, "", code), "", "{code}");
        }
    }
}

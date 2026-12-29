//! Tells the names of a file from those that only a function in it uses for something of its own.

use std::{collections::HashMap, ops::Range};

use tree_sitter::Node;

use super::exports::{children, text};

/// The parts of the code in which a name stands for something local.
pub struct Scopes<'a>(HashMap<&'a str, Vec<Range<usize>>>);

impl<'a> Scopes<'a> {
    pub fn of(root: Node, code: &'a str) -> Self {
        let mut scopes = Self(HashMap::new());
        // Each part comes with the innermost one around it that has names of its own.
        let mut left = vec![(root, None)];
        while let Some((node, around)) = left.pop() {
            scopes.add(node, around, code);
            let inside = match has_own_names(node.kind()) {
                true => Some(node),
                false => around,
            };
            left.extend(children(node).into_iter().map(|child| (child, inside)));
        }
        scopes
    }

    pub fn is_local(&self, name: &str, at: usize) -> bool {
        let places = self.0.get(name);
        places.is_some_and(|places| places.iter().any(|place| place.contains(&at)))
    }

    fn add(&mut self, node: Node, around: Option<Node>, code: &'a str) {
        let field = |name| node.child_by_field_name(name);
        let (names, scope) = match node.kind() {
            "variable_declarator"
            | "function_declaration"
            | "class_declaration"
            | "class_definition" => (field("name"), around),
            "function_definition" => {
                self.put(field("name"), around, code);
                (field("parameters"), Some(node))
            }
            "arrow_function" => {
                self.put(field("parameter"), Some(node), code);
                (field("parameters"), Some(node))
            }
            "lambda" => (field("parameters"), Some(node)),
            "catch_clause" => (field("parameter"), Some(node)),
            "for_in_statement" if field("kind").is_some() => (field("left"), Some(node)),
            "formal_parameters" => (Some(node), node.parent()),
            // In Python, the first value makes the name.
            "assignment" | "for_statement" | "for_in_clause" => (field("left"), around),
            "named_expression" => (field("name"), around),
            "as_pattern_target" => (node.named_child(0), around),
            _ => return,
        };
        self.put(names, scope, code);
    }

    fn put(&mut self, names: Option<Node>, scope: Option<Node>, code: &'a str) {
        // What stands at the top level belongs to the whole file.
        let (Some(names), Some(scope)) = (names, scope) else {
            return;
        };
        let mut left = vec![names];
        while let Some(node) = left.pop() {
            let field = |name| node.child_by_field_name(name);
            match node.kind() {
                "identifier" | "shorthand_property_identifier_pattern" => {
                    let places = self.0.entry(text(node, code)).or_default();
                    match scope.kind() {
                        // The default values of parameters come from outside.
                        "function_definition" | "lambda" => {
                            let body = scope.child_by_field_name("body");
                            places.extend(body.map(|body| body.byte_range()));
                            places.push(node.byte_range());
                        }
                        _ => places.push(scope.byte_range()),
                    }
                }
                "assignment_pattern" | "object_assignment_pattern" => left.extend(field("left")),
                "pair_pattern" => left.extend(field("value")),
                "required_parameter" | "optional_parameter" => left.extend(field("pattern")),
                "default_parameter" | "typed_default_parameter" => left.extend(field("name")),
                "typed_parameter" => left.extend(node.named_child(0)),
                "object_pattern"
                | "array_pattern"
                | "rest_pattern"
                | "formal_parameters"
                | "parameters"
                | "lambda_parameters"
                | "pattern_list"
                | "tuple_pattern"
                | "list_pattern"
                | "list_splat_pattern"
                | "dictionary_splat_pattern" => {
                    left.extend(children(node));
                }
                _ => {}
            }
        }
    }
}

fn has_own_names(kind: &str) -> bool {
    matches!(
        kind,
        "statement_block"
            | "for_statement"
            | "for_in_statement"
            | "function_definition"
            | "lambda"
            | "list_comprehension"
            | "set_comprehension"
            | "dictionary_comprehension"
            | "generator_expression"
    )
}

//! Finds names that a file uses, but neither defines nor imports, although another file of the project has them.
//! That is no syntax error either, and a program only stops at it once it gets there.

use std::{collections::BTreeSet, path::Path};

use super::{built_in, exports::text, python, script};
use crate::syntax;

/// Each of them can take a search through the project.
const MAX_NAMES: usize = 10;

/// Tells the role of a name from the kind of the code around it, and its field in that.
type RoleOf = fn(&str, Option<&str>) -> Role;

/// What a place in the code does with a name.
enum Role {
    Uses,
    /// It is the name of something that belongs to an object or a call.
    Other,
    /// It gives the name a meaning, or it is not known whether it does.
    Defines,
}

pub fn errors(root: &Path, path: &Path, content: &[u8]) -> Vec<String> {
    let unknown = unknown(path, content).unwrap_or_default();
    let unknown = unknown.into_iter().take(MAX_NAMES);
    let errors = unknown.filter_map(|name| {
        let place = match script::is_script(path) {
            true => script::place_of(root, path, content, &name),
            false => python::place_of(root, path, &name),
        }?;
        let what = match &place.line {
            Some(line) => format!("Add this line at the top: {line}"),
            None => "Import it from there.".into(),
        };
        Some(format!(
            "{name} is used, but neither defined nor imported in this file. {} has it. {what}",
            place.file
        ))
    });
    errors.collect()
}

/// `None` if the file can have names that are not in its text.
fn unknown(path: &Path, content: &[u8]) -> Option<BTreeSet<String>> {
    let known = match script::is_script(path) {
        true => built_in::IN_SCRIPTS,
        false => built_in::IN_PYTHON,
    };
    let mut names = free(path, content, false)?;
    names.retain(|name| !known.split_whitespace().any(|known| known == name));
    Some(names)
}

/// The names that a file uses without a definition, also those that the language has. `None` as above, which is
/// also so for a script that is no module, unless `is_alone` says that it shares no names with others.
pub fn free(path: &Path, content: &[u8], is_alone: bool) -> Option<BTreeSet<String>> {
    let (tree, code) = syntax::parse(path, content)?;
    let root = tree.root_node();
    if root.has_error() {
        return None;
    }
    let is_script = script::is_script(path);
    let role: RoleOf = match is_script {
        true => role_in_script,
        false => role_in_python,
    };
    let mut is_module = !is_script || is_alone;
    let (mut used, mut defined) = (BTreeSet::new(), BTreeSet::new());
    let mut left = vec![root];
    while let Some(node) = left.pop() {
        let mut cursor = node.walk();
        let mut goes_on = cursor.goto_first_child();
        while goes_on {
            let child = cursor.node();
            match child.kind() {
                "wildcard_import" => return None,
                // This passes names on, but the file itself does not get them.
                "export_statement" if child.child_by_field_name("source").is_some() => {
                    is_module = true
                }
                "shorthand_property_identifier" => {
                    used.insert(text(child, code));
                }
                "identifier" | "shorthand_property_identifier_pattern" => {
                    let name = text(child, code);
                    match role(node.kind(), cursor.field_name()) {
                        Role::Uses => used.insert(name),
                        Role::Defines => defined.insert(name),
                        Role::Other => false,
                    };
                }
                kind => {
                    is_module |= matches!(kind, "export_statement" | "import_statement");
                    left.push(child);
                }
            }
            goes_on = cursor.goto_next_sibling();
        }
    }
    let makes_names = !is_script && python::makes_names(code);
    // Older scripts in a page share all their names.
    if !is_module || makes_names {
        return None;
    }
    let free = used.difference(&defined);
    Some(free.map(|name| (*name).to_owned()).collect())
}

fn role_in_script(parent: &str, field: Option<&str>) -> Role {
    match (parent, field) {
        (
            "arguments"
            | "array"
            | "await_expression"
            | "binary_expression"
            | "call_expression"
            | "class_heritage"
            | "jsx_closing_element"
            | "jsx_expression"
            | "jsx_opening_element"
            | "jsx_self_closing_element"
            | "member_expression"
            | "new_expression"
            | "pair"
            | "parenthesized_expression"
            | "return_statement"
            | "spread_element"
            | "subscript_expression"
            | "template_substitution"
            | "ternary_expression",
            _,
        )
        | ("arrow_function", Some("body"))
        | ("variable_declarator", Some("value"))
        | ("assignment_expression", Some("right")) => Role::Uses,
        _ => Role::Defines,
    }
}

fn role_in_python(parent: &str, field: Option<&str>) -> Role {
    match (parent, field) {
        ("attribute", Some("attribute")) | ("keyword_argument", Some("name")) => Role::Other,
        (
            "argument_list"
            | "attribute"
            | "await"
            | "binary_operator"
            | "boolean_operator"
            | "call"
            | "comparison_operator"
            | "conditional_expression"
            | "decorator"
            | "dictionary_splat"
            | "if_clause"
            | "interpolation"
            | "keyword_argument"
            | "list"
            | "list_splat"
            | "not_operator"
            | "pair"
            | "parenthesized_expression"
            | "raise_statement"
            | "return_statement"
            | "set"
            | "subscript"
            | "tuple"
            | "type"
            | "unary_operator",
            _,
        )
        | ("assignment" | "for_statement" | "for_in_clause", Some("right"))
        | ("generator_expression" | "list_comprehension" | "set_comprehension", Some("body")) => {
            Role::Uses
        }
        _ => Role::Defines,
    }
}

#[cfg(test)]
mod tests {
    use super::{super::testing::project, *};

    const USER: (&str, &str) = (
        "src/user.js",
        "export function findUser() {}\nexport const Card = 1, test = 1;\n",
    );

    fn check(files: &[(&str, &str)], name: &str, code: &str) -> Vec<String> {
        let dir = project(files);
        errors(dir.path(), &dir.path().join(name), code.as_bytes())
    }

    #[test]
    fn a_name_that_another_file_has_is_found_in_scripts() {
        let line = "import { findUser } from \"./user.js\";";
        for code in [
            "import { x } from './x.js';\nx.map(findUser);\n",
            "export const names = (ids) => ids.map((id) => findUser(id).name);\n",
            "export const users = { findUser };\n",
            // Passing it on does not make it known here.
            "export { findUser } from './user.js';\nfindUser(1);\n",
        ] {
            let errors = check(&[USER], "src/list.js", code);
            assert_eq!(errors.len(), 1, "{code}");
            assert!(errors[0].contains(line), "{errors:?}");
        }
        let errors = check(&[USER], "index.ts", "export const a = findUser();\n");
        assert!(errors[0].ends_with("from \"./src/user\";"), "{errors:?}");
        let errors = check(&[USER], "a.jsx", "export const a = () => <Card x={1} />;\n");
        assert!(errors[0].starts_with("Card is used"), "{errors:?}");
    }

    #[test]
    fn scripts_that_know_their_names_are_fine() {
        for code in [
            "import { findUser } from './user.js';\nfindUser();\n",
            "import { getUser as findUser } from './old.js';\nfindUser();\n",
            "import * as users from './user.js';\nusers.findUser();\n",
            "export function run(findUser) { return findUser(); }\n",
            "export const run = findUser => findUser();\n",
            "export const run = ({ findUser }) => findUser();\n",
            "export const run = ({ a: findUser }, [Card]) => findUser(Card);\n",
            "const { findUser } = load();\nexport default findUser();\n",
            "export class A { findUser() { return this.findUser(); } }\n",
            "export const found = typeof findUser === 'function' && findUser();\n",
            "export const a = { findUser: 1 };\nunknownToAll();\ntest('it works');\n",
            // A script of a page, which can have it from another one.
            "findUser();\n",
        ] {
            assert_eq!(check(&[USER], "src/list.js", code), [""; 0], "{code}");
        }
    }

    #[test]
    fn python_is_checked_too() {
        let files = [
            ("shop/__init__.py", ""),
            (
                "shop/prices.py",
                "def total(items): pass\nclass Cart: pass\n",
            ),
            ("stats.py", "def mean(numbers): pass\ndef print(): pass\n"),
        ];
        for (name, code, expected) in [
            ("a.py", "print(mean([1]))\n", "from stats import mean"),
            ("shop/a.py", "x = Cart()\n", "from .prices import Cart"),
            ("a.py", "x: Cart = 1\n", "Import it from there."),
            (
                "a.py",
                "x = [total(i) for i in y]\n",
                "Import it from there.",
            ),
        ] {
            let errors = check(&files, name, code);
            assert_eq!(errors.len(), 1, "{code}");
            assert!(errors[0].ends_with(expected), "{errors:?}");
        }
        for code in [
            "from stats import mean\nmean(1)\n",
            "from stats import median as mean\nmean(1)\n",
            "try:\n    from fast import mean\nexcept ImportError:\n    mean = None\nmean(1)\n",
            "from stats import *\nmean(1)\n",
            "import stats\nstats.mean(1)\nf(mean=1)\n",
            "def f(mean): return mean(1)\n",
            "def f(mean=None): return mean\n",
            "for mean in x: f(mean)\n",
            "with open('a') as mean: f(mean)\n",
            "y = [mean for mean in x]\n",
            "if (mean := 1): f(mean)\n",
            "a, mean = 1, 2\nf(mean)\n",
            "globals()['mean'] = 1\nmean(1)\n",
        ] {
            assert_eq!(check(&files, "a.py", code), [""; 0], "{code}");
        }
    }
}

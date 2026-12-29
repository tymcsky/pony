//! Finds code that runs, but can never do what it says, such as a comparison that is always false. A small model
//! trusts its own code, and looks everywhere else for the reason of a wrong result. Only what is certain counts.

use std::path::Path;

use tree_sitter::Node;

use super::{MAX_DEPTH, described, parse};

const MAX_SHOWN: usize = 3;

/// What `typeof` can give.
const TYPES: [&str; 8] = [
    "undefined",
    "object",
    "boolean",
    "number",
    "bigint",
    "string",
    "symbol",
    "function",
];
/// Methods of lists that use what their function gives back.
const USE_RESULT: [&str; 10] = [
    "map",
    "filter",
    "flatMap",
    "reduce",
    "find",
    "findIndex",
    "some",
    "every",
    "sort",
    "toSorted",
];

/// Describes the slips that a change brought into a file.
pub fn new_slips(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<String> {
    let known = before.map_or(Vec::new(), |before| all(path, before));
    let mut new = all(path, after);
    // A line that only moved is not new.
    new.retain(|slip| !known.iter().any(|known| known.is_same(slip)));
    if new.is_empty() {
        return None;
    }
    let lines = new.iter().take(MAX_SHOWN).map(|slip| slip.text.as_str());
    Some(format!(
        "[The change was made, but this code cannot do what it says. Correct it next:]\n{}\n",
        lines.collect::<Vec<_>>().join("\n")
    ))
}

struct Slip {
    /// The code and what is wrong with it.
    what: String,
    /// The same with its line.
    text: String,
}

impl Slip {
    fn is_same(&self, other: &Self) -> bool {
        self.what == other.what
    }
}

fn all(path: &Path, content: &[u8]) -> Vec<Slip> {
    let ending = path.extension().and_then(|ending| ending.to_str());
    let look: fn(Node, &str) -> Option<String> = match ending.unwrap_or_default() {
        "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx" => in_javascript,
        "py" => in_python,
        _ => return Vec::new(),
    };
    let mut found = Vec::new();
    if let Some((tree, text)) = parse(path, content) {
        collect(tree.root_node(), text, look, 0, &mut found);
    }
    found
}

fn collect(
    node: Node,
    text: &str,
    look: fn(Node, &str) -> Option<String>,
    depth: usize,
    found: &mut Vec<Slip>,
) {
    if depth == MAX_DEPTH {
        return;
    }
    if let Some(what) = look(node, text) {
        found.push(Slip {
            text: described(text, node.start_byte(), &what),
            what: format!("{what}{}", code(node, text)),
        });
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        collect(child, text, look, depth + 1, found);
    }
}

fn in_javascript(node: Node, text: &str) -> Option<String> {
    match node.kind() {
        "variable_declarator" => list_by_name(node, "name", "value", text),
        "assignment_expression" => list_by_name(node, "left", "right", text),
        "binary_expression" => comparison(node, text),
        "if_statement" | "while_statement" => {
            always_true(node.child_by_field_name("condition")?, "||", text)
        }
        "call_expression" => without_return(node, text),
        _ => None,
    }
}

fn in_python(node: Node, text: &str) -> Option<String> {
    match node.kind() {
        "if_statement" | "elif_clause" | "while_statement" => {
            always_true(node.child_by_field_name("condition")?, "or", text)
        }
        "assert_statement" => {
            let is_pair = node.named_child(0)?.kind() == "tuple";
            is_pair.then(|| {
                "this checks a tuple, which is always true. Take the round brackets away".into()
            })
        }
        "assignment" => nothing_from_list(node, text),
        _ => None,
    }
}

/// `const { a, b } = [1, 2]`
fn list_by_name(node: Node, left: &str, right: &str, text: &str) -> Option<String> {
    let pattern = node.child_by_field_name(left)?;
    if pattern.kind() != "object_pattern" || !is_list(node.child_by_field_name(right)?) {
        return None;
    }
    let mut cursor = pattern.walk();
    let mut names = Vec::new();
    for name in pattern.named_children(&mut cursor) {
        // Lists have a few names too, such as `length`.
        if name.kind() != "shorthand_property_identifier_pattern" || code(name, text) == "length" {
            return None;
        }
        names.push(code(name, text));
    }
    let names = names.join(", ");
    (!names.is_empty()).then(|| {
        format!(
            "{{ {names} }} takes values by name, but on the right is a list, so they are undefined. Write [{names}]"
        )
    })
}

/// Whether this is a list in any case.
fn is_list(node: Node) -> bool {
    match node.kind() {
        "array" => true,
        "parenthesized_expression" => node.named_child(0).is_some_and(is_list),
        "ternary_expression" => ["consequence", "alternative"]
            .iter()
            .all(|side| node.child_by_field_name(side).is_some_and(is_list)),
        _ => false,
    }
}

/// `x === NaN`, `x === []` and `typeof x === "array"`
fn comparison(node: Node, text: &str) -> Option<String> {
    let sign = code(node.child_by_field_name("operator")?, text);
    if !["===", "!==", "==", "!="].contains(&sign) {
        return None;
    }
    let result = sign.starts_with('!');
    let sides = [
        node.child_by_field_name("left")?,
        node.child_by_field_name("right")?,
    ];
    for (one, other) in [(sides[0], sides[1]), (sides[1], sides[0])] {
        let value = code(other, text);
        // The loose comparison turns lists and objects into text first.
        let is_strict = sign.len() == 3;
        let better = match one.kind() {
            _ if code(one, text) == "NaN" => format!("Use Number.isNaN({value})"),
            "array" if is_strict && one.named_child_count() == 0 => {
                format!("Compare {value}.length with 0")
            }
            "object" if is_strict && one.named_child_count() == 0 => {
                format!("Compare Object.keys({value}).length with 0")
            }
            "string" if code(other, text).starts_with("typeof ") => {
                let name = code(one, text).trim_matches(['"', '\'']);
                if TYPES.contains(&name) {
                    continue;
                }
                match name {
                    "array" => "typeof gives \"object\" for a list. Use Array.isArray".into(),
                    "null" => "typeof gives \"object\" for null. Compare with null".into(),
                    _ => format!("typeof never gives \"{name}\""),
                }
            }
            _ => continue,
        };
        return Some(format!("this comparison is always {result}. {better}"));
    }
    None
}

/// `if (x === "a" || "b")`
fn always_true(condition: Node, or: &str, text: &str) -> Option<String> {
    let condition = match condition.kind() {
        "parenthesized_expression" => condition.named_child(0)?,
        _ => condition,
    };
    let is_or = condition
        .child_by_field_name("operator")
        .is_some_and(|sign| code(sign, text) == or);
    if !is_or {
        return None;
    }
    let right = condition.child_by_field_name("right")?;
    let value = code(right, text);
    let is_text = right.kind() == "string" && !value.trim_matches(['"', '\'']).is_empty();
    let compared = condition.child_by_field_name("left")?;
    let is_comparison = [
        "binary_expression",
        "comparison_operator",
        "boolean_operator",
    ]
    .contains(&compared.kind());
    (is_text && is_comparison).then(|| {
        format!("this is always true, because {value} alone is true. Compare with {value} too")
    })
}

/// `list.map((x) => { x * 2; })`
fn without_return(call: Node, text: &str) -> Option<String> {
    let name = call
        .child_by_field_name("function")?
        .child_by_field_name("property")?;
    let name = code(name, text);
    // Nobody uses the result then, so the function is there for what it does.
    let is_used = !matches!(
        call.parent()?.kind(),
        "expression_statement" | "arrow_function"
    );
    if !USE_RESULT.contains(&name) || !is_used {
        return None;
    }
    let function = call.child_by_field_name("arguments")?.named_child(0)?;
    let body = function.child_by_field_name("body")?;
    let gives_nothing = function.kind() == "arrow_function"
        && !code(function, text).starts_with("async")
        && body.kind() == "statement_block"
        && body.named_child_count() > 0
        && !can_return(body, 0);
    gives_nothing.then(|| {
        format!(
            "the function for {name} gives nothing back, so each result is undefined. Add return"
        )
    })
}

/// Whether a function with this body gives something back, or ends in another way.
fn can_return(node: Node, depth: usize) -> bool {
    match node.kind() {
        "return_statement" | "throw_statement" => return true,
        // These have returns of their own.
        "arrow_function" | "function_expression" | "function_declaration" => return false,
        _ if depth == MAX_DEPTH => return true,
        _ => {}
    }
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .any(|child| can_return(child, depth + 1))
}

/// `numbers = numbers.sort()`, if the file shows that this is a list. Other things have such methods too.
fn nothing_from_list(node: Node, text: &str) -> Option<String> {
    let call = node
        .child_by_field_name("right")
        .filter(|right| right.kind() == "call")?;
    let function = call
        .child_by_field_name("function")
        .filter(|function| function.kind() == "attribute")?;
    let method = code(function.child_by_field_name("attribute")?, text);
    if !["append", "extend", "insert", "reverse", "sort"].contains(&method) {
        return None;
    }
    let list = function
        .child_by_field_name("object")
        .filter(|object| object.kind() == "identifier")?;
    let list = code(list, text);
    // Each value that it gets elsewhere has to be a list.
    let this = code(node, text);
    let elsewhere = text.lines().map(str::trim).filter(|line| *line != this);
    let mut values = elsewhere
        .filter_map(|line| line.strip_prefix(list)?.trim_start().strip_prefix('='))
        .map(str::trim_start)
        .filter(|value| !value.starts_with('='))
        .peekable();
    let is_list = |value: &str| {
        ["[", "list(", "sorted("]
            .iter()
            .any(|start| value.starts_with(start))
    };
    let is_made_here = values.peek().is_some() && values.all(is_list);
    let name = code(node.child_by_field_name("left")?, text);
    is_made_here.then(|| {
        format!(
            "{method} changes the list itself and gives None back, so {name} is None. Write only \
             {list}.{method}(...), and use {list}"
        )
    })
}

fn code<'a>(node: Node, text: &'a str) -> &'a str {
    &text[node.byte_range()]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slips(name: &str, code: &str) -> String {
        new_slips(Path::new(name), None, code.as_bytes()).unwrap_or_default()
    }

    #[test]
    fn code_that_cannot_do_what_it_says_is_named() {
        for (name, code, expected) in [
            (
                "a.js",
                "const { left, right } = even ? [0, n - 1] : [mid];\n",
                "Write [left, right]",
            ),
            ("a.js", "({ a } = [1]);\n", "Write [a]"),
            (
                "a.ts",
                "if (x === NaN) f();\n",
                "always false. Use Number.isNaN(x)",
            ),
            (
                "a.ts",
                "const some = list !== [];\n",
                "always true. Compare list.length",
            ),
            (
                "a.js",
                "if (typeof x === 'array') f();\n",
                "Use Array.isArray",
            ),
            (
                "a.js",
                "if (x === 'a' || 'b') f();\n",
                "because 'b' alone is true",
            ),
            (
                "a.js",
                "const b = a.map((x) => { x * 2; });\n",
                "for map gives nothing back",
            ),
            (
                "a.py",
                "if x == 'a' or 'b':\n    f()\n",
                "because 'b' alone is true",
            ),
            (
                "a.py",
                "assert (x, 'no x')\n",
                "Take the round brackets away",
            ),
            (
                "a.py",
                "names = [2, 1]\nnames = names.sort()\n",
                "line 2: sort changes the list itself",
            ),
        ] {
            let slips = slips(name, code);
            assert!(slips.contains(expected), "{code}{slips}");
        }
    }

    #[test]
    fn what_can_be_right_is_left_alone() {
        for (name, code) in [
            ("a.js", "const { length } = [1, 2];\n"),
            ("a.js", "const { a } = even ? [1] : other;\n"),
            ("a.js", "if (typeof x === 'object' || y) f();\n"),
            ("a.js", "const name = x === 'a' || 'b';\n"),
            ("a.js", "a.map((x) => { show(x); });\n"),
            (
                "a.js",
                "await Promise.all(a.map(async (x) => { await f(x); }));\n",
            ),
            (
                "a.js",
                "const b = a.map((x) => { if (x) { return 1; } });\n",
            ),
            ("a.js", "if (x == []) f();\n"),
            ("a.py", "table = table.sort()\n"),
            ("a.py", "x = [1]\nx = Index(x)\ny = x.append(2)\n"),
            ("a.py", "assert (x)\n"),
            ("a.py", "name = x == 'a' or 'b'\n"),
        ] {
            assert_eq!(slips(name, code), "", "{code}");
        }
    }

    #[test]
    fn a_slip_that_was_there_before_is_not_named() {
        let before = "if (x === NaN) f();\n";
        let after = format!("// More\n{before}");
        let path = Path::new("a.js");
        assert_eq!(
            new_slips(path, Some(before.as_bytes()), after.as_bytes()),
            None
        );
    }
}

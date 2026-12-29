//! Finds syntax errors in a file right after a change. The model then hears about them in the result of
//! its edit, and not only when it runs the program, if it does that at all.

pub mod brackets;
pub mod slips;

use std::path::Path;

use tree_sitter::{Language, Node, Parser, Tree};

use self::brackets::Brackets;

/// Larger files are often generated, and take a while.
pub const MAX_BYTES: usize = 500_000;
const MAX_SHOWN: usize = 3;
const MAX_LINE: usize = 160;
/// An error with more lines says nothing about its place.
const MAX_LINES: usize = 3;
/// Real code is not nested deeper, and a text made of brackets must not use up the stack.
pub const MAX_DEPTH: usize = 500;

/// Describes the syntax errors that a change brought into a file. A file that had some before is left
/// alone, because it probably uses something that the grammar does not know.
pub fn new_errors(path: &Path, before: Option<&[u8]>, after: &[u8]) -> Option<String> {
    let language = language(path)?;
    let errors = errors(&language, after)?;
    if errors.is_empty() || before.is_some_and(|before| !is_fine(&language, before)) {
        return None;
    }
    Some(format!(
        "[The change was made, but the file now seems to have a syntax error. Fix it next, unless your next \
         edit completes the change or you are sure that it is right. Change only what is wrong with edit_file, \
         and do not write the rest again:]\n{}\n",
        errors.join("\n")
    ))
}

/// Whether both files are code of one language, by their names.
pub fn is_same_language(one: &Path, other: &Path) -> bool {
    let (one, other) = (language(one), language(other));
    one.is_some() && one == other
}

fn is_fine(language: &Language, text: &[u8]) -> bool {
    errors(language, text).is_some_and(|errors| errors.is_empty())
}

fn language(path: &Path) -> Option<Language> {
    let ending = path.extension()?.to_str()?.to_ascii_lowercase();
    Some(match ending.as_str() {
        "py" | "pyi" => tree_sitter_python::LANGUAGE.into(),
        "js" | "mjs" | "cjs" | "jsx" => tree_sitter_javascript::LANGUAGE.into(),
        "ts" | "mts" | "cts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        "tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        "rs" => tree_sitter_rust::LANGUAGE.into(),
        "go" => tree_sitter_go::LANGUAGE.into(),
        "java" => tree_sitter_java::LANGUAGE.into(),
        "cs" => tree_sitter_c_sharp::LANGUAGE.into(),
        "gd" => tree_sitter_gdscript::LANGUAGE.into(),
        "json" => tree_sitter_json::LANGUAGE.into(),
        _ => return None,
    })
}

/// Reads a file as code in the language that its name says. `None` if that is not possible.
pub fn parse<'a>(path: &Path, text: &'a [u8]) -> Option<(Tree, &'a str)> {
    parse_as(&language(path)?, text)
}

fn parse_as<'a>(language: &Language, text: &'a [u8]) -> Option<(Tree, &'a str)> {
    if text.len() > MAX_BYTES {
        return None;
    }
    let text = std::str::from_utf8(text).ok()?;
    let mut parser = Parser::new();
    parser.set_language(language).ok()?;
    Some((parser.parse(text, None)?, text))
}

/// The first errors. `None` if the text cannot be checked.
fn errors(language: &Language, text: &[u8]) -> Option<Vec<String>> {
    let (tree, text) = parse_as(language, text)?;
    let mut found = Vec::new();
    collect(tree.root_node(), text, 0, &mut found);
    if found.is_empty() {
        return Some(Vec::new());
    }
    let brackets = Brackets::below(tree.root_node(), text).described(text);
    let mut places: Vec<String> = found
        .iter()
        .filter(|error| brackets.is_none() || error.is_clear)
        .map(|error| error.text.clone())
        .collect();
    // The parser noticed it itself.
    let is_known = found.iter().any(|error| error.is_missing);
    if let Some(brackets) = brackets.filter(|_| !is_known) {
        places.insert(0, brackets);
    }
    Some(places)
}

/// The brackets of a file that are not closed or close nothing. `None` if it cannot be read as code.
pub fn brackets(path: &Path, text: &str) -> Option<Brackets> {
    let (tree, text) = parse(path, text.as_bytes())?;
    Some(Brackets::below(tree.root_node(), text))
}

struct SyntaxError {
    text: String,
    /// Whether it is about a sign that is missing.
    is_missing: bool,
    /// Whether it is only about a few lines.
    is_clear: bool,
}

/// How many syntax errors a text has. `None` if it cannot be checked.
pub fn count_errors(path: &Path, text: &str) -> Option<usize> {
    let (tree, _) = parse(path, text.as_bytes())?;
    Some(count(tree.root_node(), 0))
}

fn count(node: Node, depth: usize) -> usize {
    if !node.has_error() || depth == MAX_DEPTH {
        return 0;
    }
    let mut cursor = node.walk();
    let inside: usize = node
        .children(&mut cursor)
        .map(|child| count(child, depth + 1))
        .sum();
    inside + usize::from(node.is_error() || node.is_missing())
}

/// The names of the functions, classes and other parts that a file defines at its top. Empty if it is no
/// code that can be read.
pub fn definitions(path: &Path, text: &[u8]) -> Vec<String> {
    let tree = language(path).and_then(|language| {
        let mut parser = Parser::new();
        parser.set_language(&language).ok()?;
        (text.len() <= MAX_BYTES).then(|| parser.parse(text, None))?
    });
    let Some(tree) = tree else {
        return Vec::new();
    };
    let mut cursor = tree.walk();
    let parts = tree.root_node().named_children(&mut cursor);
    // An import has a name too, but that is made elsewhere.
    let parts = parts.filter(|part| !part.kind().starts_with("import"));
    let names = parts.filter_map(|part| {
        // `export` and decorators stand around what they are for.
        let inner = ["declaration", "definition"];
        let inner = inner.iter().find_map(|name| part.child_by_field_name(name));
        let name = inner.unwrap_or(part).child_by_field_name("name")?;
        name.utf8_text(text).ok().map(str::to_owned)
    });
    names.collect()
}

fn collect(node: Node, text: &str, depth: usize, found: &mut Vec<SyntaxError>) {
    if !node.has_error() || found.len() == MAX_SHOWN || depth == MAX_DEPTH {
        return;
    }
    if node.is_missing() {
        // The parser notices it at the next word, which can be some lines further down.
        let end = text[..node.start_byte()].trim_end().len();
        found.push(SyntaxError {
            text: described(text, end, &format!("\"{}\" is missing", node.kind())),
            is_missing: true,
            is_clear: true,
        });
        return;
    }
    let before = found.len();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect(child, text, depth + 1, found);
    }
    // An error inside says more than the part around it.
    if node.is_error() && found.len() == before {
        let lines = node.end_position().row - node.start_position().row;
        found.push(SyntaxError {
            text: described(text, node.start_byte(), "unexpected text"),
            is_missing: false,
            is_clear: lines < MAX_LINES,
        });
    }
}

fn described(text: &str, at: usize, what: &str) -> String {
    let (number, line) = line_at(text, at);
    format!("line {number}: {what}: {line}")
}

/// The number of a line and its text.
fn line_at(text: &str, at: usize) -> (usize, String) {
    let number = text[..at].matches('\n').count() + 1;
    let line = text.lines().nth(number - 1).unwrap_or_default();
    (number, line.trim().chars().take(MAX_LINE).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(name: &str, before: Option<&str>, after: &str) -> Option<String> {
        new_errors(Path::new(name), before.map(str::as_bytes), after.as_bytes())
    }

    #[test]
    fn errors_are_found_in_each_language() {
        for (name, good, bad) in [
            (
                "a.py",
                "def f(x):\n    return x\n",
                "def f(x:\n    return x\n",
            ),
            ("a.js", "const f = (x) => x;\n", "const f = (x => { x;\n"),
            ("a.ts", "let a: number = 1;\n", "let a: number = ;\n"),
            ("a.tsx", "const a = <b>hi</b>;\n", "const a = <b>hi;\n"),
            (
                "a.rs",
                "fn main() { let a = 1; }\n",
                "fn main() { let a = ; }\n",
            ),
            (
                "a.go",
                "package a\n\nfunc f() {}\n",
                "package a\n\nfunc f( {}\n",
            ),
            ("A.java", "class A { int a; }\n", "class A { int a }\n"),
            ("A.cs", "class A { int a; }\n", "class A { int a = ; }\n"),
            ("a.gd", "func f():\n\tpass\n", "func f(:\n\tpass\n"),
            ("a.json", "{\"a\": [1]}\n", "{\"a\": [1}\n"),
        ] {
            assert_eq!(check(name, None, good), None, "{name}");
            let error = check(name, Some(good), bad);
            assert!(error.is_some_and(|e| e.contains("line ")), "{name}");
        }
    }

    #[test]
    fn the_parts_of_a_file_are_known() {
        for (name, code, expected) in [
            (
                "a.js",
                "export function a() {}\nclass B {}\nlet c = 1;\n",
                vec!["a", "B"],
            ),
            (
                "a.py",
                "from x import y\n@x\ndef a():\n    def inner(): pass\nclass B: pass\n",
                vec!["a", "B"],
            ),
            ("a.rs", "pub fn a() {}\nstruct B;\n", vec!["a", "B"]),
            ("a.txt", "function a() {}", vec![]),
        ] {
            assert_eq!(
                definitions(Path::new(name), code.as_bytes()),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn the_line_is_named() {
        let text = "let a = 1;\nfunction f() {\n  return (a;\n}\n";
        let error = check("a.js", None, text).unwrap();
        assert!(
            error.contains("line 3: \")\" is missing: return (a;"),
            "{error}"
        );
    }

    #[test]
    fn brackets_that_do_not_fit_are_named() {
        let start = "describe('a', () => {\n  it('b', () => {\n    f(1);\n";
        for (end, expected) in [
            (
                "\n  it('c', () => {\n    f(2);\n  });\n",
                "Nothing closes the \"{\" in line 2: it('b', () => {",
            ),
            // The end was meant for the first line.
            (
                "});\n",
                "Nothing closes the \"{\" in line 2: it('b', () => {",
            ),
            (
                "  });\n});\n});\n",
                "line 6: \"}\" closes nothing, because all is closed before it: });",
            ),
        ] {
            let error = check("a.js", None, &format!("{start}{end}")).unwrap();
            assert!(error.contains(expected), "{error}");
            assert!(!error.contains("line 1: unexpected"), "{error}");
        }
    }

    #[test]
    fn deep_nesting_does_no_harm() {
        check("a.js", None, &"(".repeat(100_000));
        check("a.json", None, &"[".repeat(100_000));
    }

    #[test]
    fn what_cannot_be_judged_is_left_alone() {
        assert_eq!(check("a.txt", None, "((("), None);
        // It had an error before, so the grammar may be the one that is wrong.
        assert_eq!(check("a.js", Some("let = ;;)"), "let = ;)"), None);
    }
}

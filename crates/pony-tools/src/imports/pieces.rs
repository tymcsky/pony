//! The parts of a file that stand at its top level, such as functions, each with what belongs to it. For
//! JavaScript, TypeScript and Python.

use std::{collections::BTreeSet, ops::Range, path::Path};

use tree_sitter::Node;

use super::{
    exports::{children, declared, has_word, text},
    scopes::Scopes,
    script,
};
use crate::syntax;

/// A statement that gives names a meaning.
pub struct Piece {
    pub names: Vec<String>,
    pub is_exported: bool,
    pub is_default: bool,
    /// Whether it is only a type, which is gone when the program runs.
    pub is_type: bool,
    statement: usize,
    end: usize,
    /// With the comments right above it, and up to the end of its line.
    whole: Range<usize>,
}

impl Piece {
    /// The line in which it starts, without the comments above it.
    pub fn first_line<'a>(&self, code: &'a str) -> &'a str {
        code[self.statement..].lines().next().unwrap_or_default()
    }

    /// Where it stands, without the comments above it and the end of its line.
    pub fn range(&self) -> Range<usize> {
        self.statement..self.end
    }

    pub fn code<'a>(&self, code: &'a str) -> &'a str {
        &code[self.range()]
    }

    /// Whether a part of another text is a copy of this one, apart from spaces, comments above it and the export.
    pub fn is_same(&self, code: &str, other: &Piece, other_code: &str) -> bool {
        let words = |piece: &Piece, code: &str| {
            let text = &code[piece.statement..piece.whole.end];
            let text = text.strip_prefix("export ").unwrap_or(text);
            text.split_whitespace().collect::<String>()
        };
        self.names == other.names && words(self, code) == words(other, other_code)
    }
}

/// The parts that define something. `None` if the file cannot be read as code.
pub fn of(path: &Path, code: &str) -> Option<Vec<Piece>> {
    let (tree, _) = syntax::parse(path, code.as_bytes())?;
    if tree.root_node().has_error() {
        return None;
    }
    let is_script = script::is_script(path);
    let statements = children(tree.root_node()).into_iter();
    let pieces = statements.filter_map(|statement| {
        if statement.child_by_field_name("source").is_some() {
            return None;
        }
        let is_exported = statement.kind() == "export_statement";
        let is_default = is_exported && has_word(statement, "default");
        let inner = inner(statement);
        if is_default && inner == statement {
            return None;
        }
        let names = names(statement, code, is_script)?;
        Some(Piece {
            names,
            is_exported,
            is_default,
            is_type: matches!(
                inner.kind(),
                "interface_declaration" | "type_alias_declaration"
            ),
            statement: statement.start_byte(),
            end: statement.end_byte(),
            whole: start(statement, code)..end(statement, code),
        })
    });
    Some(pieces.collect())
}

/// `export` and decorators stand around what they are for.
pub(super) fn inner(statement: Node) -> Node {
    let inner = ["declaration", "definition"];
    let mut inner = inner
        .iter()
        .filter_map(|name| statement.child_by_field_name(name));
    inner.next().unwrap_or(statement)
}

/// What a statement defines, if it is a part that can move.
pub fn names(statement: Node, code: &str, is_script: bool) -> Option<Vec<String>> {
    match is_script {
        true => declared(inner(statement), code),
        false => defined(inner(statement), code),
    }
}

fn defined(statement: Node, code: &str) -> Option<Vec<String>> {
    if matches!(statement.kind(), "function_definition" | "class_definition") {
        return declared(statement, code);
    }
    let assignment = (statement.kind() == "expression_statement")
        .then(|| statement.named_child(0))
        .flatten()
        .filter(|part| part.kind() == "assignment")?;
    let name = assignment.child_by_field_name("left")?;
    (name.kind() == "identifier").then(|| vec![text(name, code).to_owned()])
}

/// Where a statement begins with the comments right above it.
fn start(statement: Node, code: &str) -> usize {
    let mut start = statement.start_byte();
    let mut above = statement.prev_sibling();
    while let Some(comment) = above.filter(|part| part.kind() == "comment") {
        let between = &code[comment.end_byte()..start];
        let line = &code[..comment.start_byte()];
        let is_own_line = line.is_empty() || line.ends_with('\n');
        let is_for_file = text(comment, code).starts_with("#!");
        if between.matches('\n').count() != 1 || !is_own_line || is_for_file {
            break;
        }
        start = comment.start_byte();
        above = comment.prev_sibling();
    }
    start
}

/// Where a statement ends, with a comment behind it and the end of the line.
fn end(statement: Node, code: &str) -> usize {
    let after = &code[statement.end_byte()..];
    let line = after.find('\n').map_or(after.len(), |end| end + 1);
    let rest = after[..line].trim_start_matches(';').trim();
    match rest.is_empty() || rest.starts_with("//") || rest.starts_with('#') {
        true => statement.end_byte() + line,
        false => statement.end_byte(),
    }
}

/// Takes parts out of the code. Returns what is left, and what was taken, with `gap` between the parts.
pub fn cut(code: &str, pieces: &[&Piece], gap: &str) -> (String, String) {
    let (mut rest, mut taken) = (String::new(), String::new());
    let mut done = 0;
    let mut before: Option<&Piece> = None;
    for piece in pieces {
        rest.push_str(&code[done..piece.whole.start]);
        // Parts that stood close together, such as constants, stay like that.
        let was_close = before.is_some_and(|before| before.whole.end == piece.whole.start);
        if !taken.is_empty() && !was_close {
            taken.push_str(gap);
        }
        taken.push_str(&code[piece.whole.clone()]);
        if !taken.ends_with('\n') {
            taken.push('\n');
        }
        done = piece.whole.end;
        let is_gap = rest.is_empty() || rest.ends_with("\n\n");
        if is_gap {
            done = code.len() - code[done..].trim_start_matches('\n').len();
        }
        before = Some(piece);
    }
    rest.push_str(&code[done..]);
    let end = rest.trim_end().len();
    rest.truncate(end);
    if !rest.is_empty() {
        rest.push('\n');
    }
    (rest, taken)
}

/// The code with an export in front of what defines these names, where there is none.
pub fn exported(path: &Path, code: &str, names: &BTreeSet<String>) -> String {
    let mut code = code.to_owned();
    if !script::is_script(path) {
        return code;
    }
    let pieces = of(path, &code).unwrap_or_default();
    // From the end, so that the places before stay right.
    for piece in pieces.iter().rev() {
        if !piece.is_exported && piece.names.iter().any(|name| names.contains(name)) {
            code.insert_str(piece.statement, "export ");
        }
    }
    code
}

/// The names that a list such as `export { a, b as c }` hands out, each with the name that others see.
pub fn listed(path: &Path, code: &str) -> Vec<(String, String)> {
    let mut listed = Vec::new();
    each_listed(path, code, |spec| {
        let name = spec.child_by_field_name("name")?;
        let other = spec.child_by_field_name("alias").unwrap_or(name);
        listed.push((text(name, code).to_owned(), text(other, code).to_owned()));
        Some(())
    });
    listed
}

/// The code without these names in such lists.
pub fn unlisted(path: &Path, code: &str, names: &BTreeSet<String>) -> String {
    let mut code = code.to_owned();
    loop {
        let mut gone = None;
        each_listed(path, &code, |spec| {
            let name = text(spec.child_by_field_name("name")?, &code);
            if !names.contains(name) || gone.is_some() {
                return None;
            }
            let list = spec.parent()?;
            gone = Some(
                match (spec.next_named_sibling(), spec.prev_named_sibling()) {
                    (Some(next), _) => spec.start_byte()..next.start_byte(),
                    (None, Some(before)) => before.end_byte()..spec.end_byte(),
                    (None, None) => {
                        let statement = list.parent()?;
                        statement.start_byte()..end(statement, &code)
                    }
                },
            );
            Some(())
        });
        let Some(gone) = gone else {
            return code;
        };
        code.replace_range(gone, "");
    }
}

fn each_listed(path: &Path, code: &str, mut visit: impl FnMut(Node) -> Option<()>) {
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return;
    };
    for statement in children(tree.root_node()) {
        let is_list = statement.kind() == "export_statement"
            && statement.child_by_field_name("source").is_none();
        if !is_list {
            continue;
        }
        let lists = children(statement).into_iter();
        for list in lists.filter(|part| part.kind() == "export_clause") {
            for spec in children(list) {
                visit(spec);
            }
        }
    }
}

/// The names that get another value somewhere in the code after they were made.
pub fn assigned(path: &Path, code: &str) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return names;
    };
    let is_script = script::is_script(path);
    let scopes = Scopes::of(tree.root_node(), code);
    let mut left = vec![tree.root_node()];
    while let Some(node) = left.pop() {
        let targets = match node.kind() {
            "update_expression" => node.child_by_field_name("argument").into_iter().collect(),
            "assignment_expression" | "augmented_assignment_expression" if is_script => {
                node.child_by_field_name("left").into_iter().collect()
            }
            "global_statement" => children(node),
            _ => Vec::new(),
        };
        let targets = targets
            .into_iter()
            .filter(|node| node.kind() == "identifier")
            // `global` says that the name is not a local one.
            .filter(|target| {
                node.kind() == "global_statement"
                    || !scopes.is_local(text(*target, code), target.start_byte())
            });
        names.extend(targets.map(|node| text(node, code).to_owned()));
        left.extend(children(node));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cut_out(name: &str, code: &str, wanted: &[&str]) -> (String, String) {
        let pieces = of(Path::new(name), code).unwrap();
        let pieces: Vec<&Piece> = pieces
            .iter()
            .filter(|piece| {
                piece
                    .names
                    .iter()
                    .any(|name| wanted.contains(&name.as_str()))
            })
            .collect();
        cut(code, &pieces, "\n")
    }

    #[test]
    fn a_part_takes_its_comments_with_it() {
        let code = "#!/usr/bin/env node\n// About a.\n/** Does a. */\nexport function a() {}\n\n\
                    const b = 1; // one\nconst c = 2;\n\n// Apart.\n\nclass D {}\n";
        assert_eq!(
            cut_out("a.js", code, &["a", "b", "D"]),
            (
                "#!/usr/bin/env node\n\nconst c = 2;\n\n// Apart.\n".into(),
                "// About a.\n/** Does a. */\nexport function a() {}\n\nconst b = 1; // one\n\nclass D {}\n"
                    .into()
            )
        );
        let code =
            "import x\n\n\nLIMIT = 1\n\n\n@x\n# why\ndef a():\n    pass\n\n\ndef b(): pass\n";
        assert_eq!(
            cut_out("a.py", code, &["a", "LIMIT"]),
            (
                "import x\n\n\ndef b(): pass\n".into(),
                "LIMIT = 1\n\n@x\n# why\ndef a():\n    pass\n".into()
            )
        );
    }

    #[test]
    fn names_can_be_exported() {
        let names = BTreeSet::from(["a".to_owned(), "b".to_owned()]);
        let path = Path::new("a.js");
        let code = "// About a.\nfunction a() {}\nexport const b = 1;\nclass C {}\n";
        assert_eq!(
            exported(path, code, &names),
            code.replace("function", "export function")
        );
        let code = "let a, b, c;\nexport { a, c as d, b };\n";
        assert_eq!(
            unlisted(path, code, &names),
            "let a, b, c;\nexport { c as d };\n"
        );
        assert_eq!(unlisted(path, "export { a };\n", &names), "");
        assert_eq!(listed(path, code)[1], ("c".into(), "d".into()));
    }

    #[test]
    fn changed_names_are_known() {
        let code = "let a = 1, b = 2;\nconst f = () => { a++; b += 1; c.d = 1; };\n";
        assert_eq!(
            assigned(Path::new("a.js"), code)
                .into_iter()
                .collect::<Vec<_>>(),
            ["a", "b"]
        );
        let code = "n = 1\ndef f():\n    global n\n    n += 1\n    m = 1\n";
        let names = assigned(Path::new("a.py"), code);
        assert_eq!(names.into_iter().collect::<Vec<_>>(), ["n"]);
    }
}

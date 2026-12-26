//! Adds single names to the imports of a file, and takes them out again. For JavaScript, TypeScript and Python.

use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use tree_sitter::Node;

use super::{
    exports::{children, has_word, quoted, text},
    python, script,
};
use crate::syntax;

/// All that a module has, and the default export of one.
pub const ALL: &str = "*";
pub const DEFAULT: &str = "default";

/// A name that a file gets from another one, or only passes on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Binding {
    /// What the file calls it.
    pub local: String,
    /// What the other file calls it, [`ALL`] or [`DEFAULT`].
    pub remote: String,
    /// The other file, as the import writes it.
    pub source: String,
    /// `import`, `import type`, `export` or `export type`. Always `import` in Python.
    pub verb: &'static str,
    /// Whether only this name is a type, as in `import { type A, b }`.
    is_type: bool,
    /// Where the name is in the text, with its other one, and the whole statement.
    at: Range<usize>,
    statement: Range<usize>,
}

impl Binding {
    pub fn is_passed_on(&self) -> bool {
        self.verb.starts_with("export")
    }

    /// The same name from another file.
    pub fn from(&self, source: String) -> Self {
        Self {
            source,
            ..self.clone()
        }
    }

    pub fn new(name: &str, source: String, verb: &'static str) -> Self {
        Self {
            local: name.into(),
            remote: name.into(),
            source,
            verb,
            is_type: false,
            at: 0..0,
            statement: 0..0,
        }
    }

    /// A whole module of Python, under its own short name.
    pub fn module(source: &str) -> Self {
        let Some(dot) = source.rfind('.') else {
            return Self {
                remote: ALL.into(),
                ..Self::new(source, source.into(), "import")
            };
        };
        let (folder, name) = (&source[..dot], &source[dot + 1..]);
        // The dots at the start say which folder it is.
        let is_relative = folder.chars().all(|c| c == '.');
        let folder = if is_relative { &source[..=dot] } else { folder };
        Self::new(name, folder.into(), "import")
    }

    pub fn written(&self) -> String {
        match self.local == self.remote {
            true => self.local.clone(),
            false => format!("{} as {}", self.remote, self.local),
        }
    }

    /// A statement for this name alone. `like` is another one of the file, whose style it takes on.
    fn line(&self, is_script: bool, like: Option<&str>) -> String {
        let (name, source) = (self.written(), &self.source);
        if !is_script {
            return match self.remote == ALL {
                true if self.local == *source => format!("import {source}"),
                true => format!("import {source} as {}", self.local),
                false => format!("from {source} import {name}"),
            };
        }
        let what = match self.remote.as_str() {
            ALL => name,
            DEFAULT if !self.is_passed_on() => self.local.clone(),
            _ => format!("{{ {name} }}"),
        };
        let quote = like.map_or('"', |like| if like.contains('\'') { '\'' } else { '"' });
        let end = if like.is_none_or(|like| like.ends_with(';')) {
            ";"
        } else {
            ""
        };
        format!("{} {what} from {quote}{source}{quote}{end}", self.verb)
    }
}

/// The names that a file gets by the imports at its top level.
pub fn of(path: &Path, code: &str) -> Vec<Binding> {
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return Vec::new();
    };
    let read = match script::is_script(path) {
        true => in_script,
        false => in_python,
    };
    let statements = children(tree.root_node()).into_iter();
    statements
        .flat_map(|statement| read(statement, code))
        .collect()
}

fn in_script(statement: Node, code: &str) -> Vec<Binding> {
    let Some(source) = statement.child_by_field_name("source") else {
        return Vec::new();
    };
    let whole = text(statement, code);
    let verbs = ["import type", "export type", "import", "export"];
    let Some(verb) = verbs.into_iter().find(|verb| whole.starts_with(verb)) else {
        return Vec::new();
    };
    let type_of = |verb| match verb {
        "import" => "import type",
        "export" => "export type",
        verb => verb,
    };
    let binding = |local: &str, remote: &str, node: Node| Binding {
        local: local.into(),
        remote: remote.into(),
        source: quoted(source, code),
        verb: match has_word(node, "type") {
            true => type_of(verb),
            false => verb,
        },
        is_type: has_word(node, "type"),
        at: node.byte_range(),
        statement: statement.byte_range(),
    };
    let named = |list: Node| {
        let specs = children(list).into_iter().filter_map(|spec| {
            let name = text(spec.child_by_field_name("name")?, code);
            let alias = spec.child_by_field_name("alias");
            Some(binding(
                alias.map_or(name, |alias| text(alias, code)),
                name,
                spec,
            ))
        });
        specs.collect::<Vec<_>>()
    };
    let mut found = Vec::new();
    for part in children(statement) {
        match part.kind() {
            "export_clause" => found.extend(named(part)),
            "import_clause" => {
                for part in children(part) {
                    match part.kind() {
                        "identifier" => found.push(binding(text(part, code), DEFAULT, part)),
                        "named_imports" => found.extend(named(part)),
                        "namespace_import" => {
                            let name = children(part).into_iter().next();
                            found.extend(name.map(|name| binding(text(name, code), ALL, part)));
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    // The grammar does not know `export type * from`.
    let before = code[statement.start_byte()..source.start_byte()].trim_end();
    let before = before.strip_suffix("from").unwrap_or(before);
    if before.trim_end().ends_with('*') {
        found.push(binding(ALL, ALL, source));
    }
    found
}

pub fn in_python(statement: Node, code: &str) -> Vec<Binding> {
    let module = statement.child_by_field_name("module_name");
    if !statement.kind().starts_with("import") {
        return Vec::new();
    }
    let mut cursor = statement.walk();
    let mut names: Vec<Node> = statement
        .children_by_field_name("name", &mut cursor)
        .collect();
    let all = children(statement).into_iter();
    names.extend(all.filter(|part| part.kind() == "wildcard_import"));
    let bindings = names.into_iter().map(|node| {
        let name = text(node.child_by_field_name("name").unwrap_or(node), code);
        let alias = node.child_by_field_name("alias");
        let first = match module {
            Some(_) => name,
            // `import a.b` gives the name `a`.
            None => name.split('.').next().unwrap_or(name),
        };
        Binding {
            local: alias.map_or(first, |alias| text(alias, code)).into(),
            remote: if module.is_some() { name } else { ALL }.into(),
            source: module.map_or(name, |module| text(module, code)).into(),
            verb: "import",
            is_type: false,
            at: node.byte_range(),
            statement: statement.byte_range(),
        }
    });
    bindings.collect()
}

/// The code without the first name from the imports that `is_meant` picks. `None` if there is none.
fn without_first(path: &Path, code: &str, is_meant: &dyn Fn(&Binding) -> bool) -> Option<String> {
    let all = of(path, code);
    let gone = all.iter().find(|binding| is_meant(binding))?;
    let same = all.iter().filter(|b| b.statement == gone.statement);
    let same: Vec<&Binding> = same.collect();
    let at = same.iter().position(|binding| *binding == gone)?;
    let range = match (same.get(at + 1), at.checked_sub(1)) {
        (None, None) => {
            let after = &code[gone.statement.end..];
            let line = after.find('\n').map_or(after.len(), |end| end + 1);
            // Something else can stand behind it in the same line.
            let is_alone = after[..line]
                .trim_matches([';', ' ', '\r', '\n'])
                .is_empty();
            gone.statement.start..gone.statement.end + if is_alone { line } else { 0 }
        }
        // A default import stands before the braces, and what is in them needs no comma then.
        (Some(next), _) if gone.remote == DEFAULT => {
            let between = &code[gone.at.end..next.at.start];
            gone.at.start..gone.at.end + between.find(['{', '*']).unwrap_or(between.len())
        }
        (Some(next), _) => gone.at.start..next.at.start,
        (None, Some(before)) if same[before].remote == DEFAULT => {
            let rest = &code[gone.at.end..gone.statement.end];
            same[before].at.end..gone.at.end + rest.find('}').map_or(0, |end| end + 1)
        }
        (None, Some(before)) => same[before].at.end..gone.at.end,
    };
    Some(format!("{}{}", &code[..range.start], &code[range.end..]))
}

/// The code without the names from the imports that `is_meant` picks.
pub fn without(path: &Path, code: &str, is_meant: &dyn Fn(&Binding) -> bool) -> String {
    let mut code = code.to_owned();
    while let Some(less) = without_first(path, &code, is_meant) {
        code = less;
    }
    code
}

/// The code with one more name in its imports. If it has none, they look like those in `other`.
pub fn with(path: &Path, code: &str, new: &Binding, other: &str) -> String {
    let all = of(path, code);
    let is_same = |old: &&Binding| {
        (&old.local, &old.remote, &old.source) == (&new.local, &new.remote, &new.source)
            && old.is_passed_on() == new.is_passed_on()
    };
    if all.iter().any(|old| is_same(&old)) {
        return code.into();
    }
    let is_named = |binding: &Binding| ![ALL, DEFAULT].contains(&&*binding.remote);
    let beside = all.iter().rev().find(|old| {
        old.source == new.source
            && old.verb == new.verb
            && !old.is_type
            && is_named(old)
            && is_named(new)
    });
    if let Some(old) = beside {
        let (before, after) = code.split_at(old.at.end);
        return format!("{before}, {}{after}", new.written());
    }
    let last_line =
        |all: &[Binding], code: &str| Some(code[all.last()?.statement.clone()].to_owned());
    let like = last_line(&all, code).or_else(|| last_line(&of(path, other), other));
    let line = new.line(script::is_script(path), like.as_deref());
    if let Some(end) = end_of_first(path, code) {
        let end = end + code[end..].find('\n').unwrap_or(code.len() - end);
        return format!("{}\n{line}{}", &code[..end], &code[end..]);
    }
    let (before, after) = code.split_at(top(path, code));
    let gap = if after.is_empty() || after.starts_with('\n') {
        ""
    } else {
        "\n"
    };
    format!("{before}{line}\n{gap}{after}")
}

/// Where the imports at the start end. Python also has some further down, which come too late for others.
fn end_of_first(path: &Path, code: &str) -> Option<usize> {
    let (tree, _) = syntax::parse(path, code.as_bytes())?;
    let mut end = None;
    for part in children(tree.root_node()) {
        let is_import = matches!(
            part.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        );
        if is_import || part.child_by_field_name("source").is_some() {
            end = Some(part.end_byte());
        } else if !can_be_between(part, code) {
            break;
        }
    }
    end
}

/// Whether something may stand between imports without a use for them, such as a change of the search path.
fn can_be_between(statement: Node, code: &str) -> bool {
    let makes_name =
        |part: Node| part.kind() == "assignment" && !text(part, code).starts_with("__");
    match statement.kind() {
        "comment" | "hash_bang_line" | "try_statement" | "if_statement" => true,
        "expression_statement" => !statement.named_child(0).is_some_and(makes_name),
        _ => false,
    }
}

/// Where the first import can stand: behind what has to be at the very top.
pub fn top(path: &Path, code: &str) -> usize {
    let Some((tree, _)) = syntax::parse(path, code.as_bytes()) else {
        return 0;
    };
    let mut end = 0;
    for part in children(tree.root_node()) {
        let is_text = part.kind() == "expression_statement"
            && children(part)
                .first()
                .is_some_and(|part| part.kind() == "string");
        let after = &code[part.end_byte()..];
        // A comment right above a function belongs to it.
        let is_apart = after.starts_with("\n\n") || after.trim().is_empty();
        let is_top = match part.kind() {
            "hash_bang_line" => true,
            "comment" => text(part, code).starts_with("#!") || is_apart,
            _ => is_text,
        };
        if !is_top {
            break;
        }
        end = part.end_byte() + after.find('\n').map_or(after.len(), |line| line + 1);
    }
    end
}

/// The file of the project that an import means.
pub fn file_of(root: &Path, path: &Path, source: &str) -> Option<PathBuf> {
    match script::is_script(path) {
        true => script::file_of(root, path.parent()?, source),
        false => python::file_of(root, path.parent()?, source),
    }
}

/// How `path` writes an import of `target`. `like` is how it wrote one of `old`, which is in the same project.
pub fn source_of(
    root: &Path,
    path: &Path,
    target: &Path,
    like: Option<(&str, &Path)>,
) -> Option<String> {
    match script::is_script(path) {
        true => script::source_like(root, path, target, like.map(|(source, _)| source)),
        false => python::source_of(root, path, target, like),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removed(name: &str, code: &str, local: &str) -> String {
        without(Path::new(name), code, &|binding| binding.local == local)
    }

    #[test]
    fn names_are_taken_out_of_imports() {
        for (code, name, expected) in [
            (
                "import { a, b } from './x.js';\nb();\n",
                "a",
                "import { b } from './x.js';\nb();\n",
            ),
            (
                "import { a, b } from './x.js';\n",
                "b",
                "import { a } from './x.js';\n",
            ),
            ("import { c as a } from './x.js';\nb();\n", "a", "b();\n"),
            (
                "import d, { a } from './x.js';\n",
                "a",
                "import d from './x.js';\n",
            ),
            (
                "import d, { a } from './x.js';\n",
                "d",
                "import { a } from './x.js';\n",
            ),
            (
                "import d, * as a from './x.js';\n",
                "d",
                "import * as a from './x.js';\n",
            ),
            (
                "export { a, b } from './x.js';\n",
                "a",
                "export { b } from './x.js';\n",
            ),
            (
                "import {\n  a,\n  b,\n} from './x.js';\n",
                "b",
                "import {\n  a,\n} from './x.js';\n",
            ),
        ] {
            assert_eq!(removed("a.js", code, name), expected, "{code}");
        }
        for (code, name, expected) in [
            ("from x import a, b as c\n", "c", "from x import a\n"),
            (
                "from x import (\n    a,\n    b,\n)\n",
                "a",
                "from x import (\n    b,\n)\n",
            ),
            ("import x.y as z\nb()\n", "z", "b()\n"),
        ] {
            assert_eq!(removed("a.py", code, name), expected, "{code}");
        }
    }

    #[test]
    fn names_are_added_to_imports() {
        let added = |name: &str, code: &str| {
            let source = if name.ends_with("py") { "x" } else { "./x.js" };
            with(
                Path::new(name),
                code,
                &Binding::new("n", source.into(), "import"),
                "",
            )
        };
        for (code, expected) in [
            (
                "import { a } from './x.js';\n",
                "import { a, n } from './x.js';\n",
            ),
            (
                "import a from './y.js'\nb()\n",
                "import a from './y.js'\nimport { n } from './x.js'\nb()\n",
            ),
            ("b();\n", "import { n } from \"./x.js\";\n\nb();\n"),
            (
                "#!/usr/bin/env node\nb();\n",
                "#!/usr/bin/env node\nimport { n } from \"./x.js\";\n\nb();\n",
            ),
            (
                "// About b.\nb();\n",
                "import { n } from \"./x.js\";\n\n// About b.\nb();\n",
            ),
            (
                "// License\n\nb();\n",
                "// License\nimport { n } from \"./x.js\";\n\nb();\n",
            ),
            (
                "import { n } from './x.js';\n",
                "import { n } from './x.js';\n",
            ),
        ] {
            assert_eq!(added("a.js", code), expected);
        }
        for (code, expected) in [
            (
                "from x import (\n    a,\n)\n",
                "from x import (\n    a, n,\n)\n",
            ),
            (
                "\"\"\"About it.\"\"\"\n\nb()\n",
                "\"\"\"About it.\"\"\"\nfrom x import n\n\nb()\n",
            ),
            ("import os\nb()\n", "import os\nfrom x import n\nb()\n"),
            (
                "import os\nos.c()\nimport d\nB = 1\nimport e\n",
                "import os\nos.c()\nimport d\nfrom x import n\nB = 1\nimport e\n",
            ),
        ] {
            assert_eq!(added("a.py", code), expected);
        }
    }
}

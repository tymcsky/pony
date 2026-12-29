//! The imports of JavaScript and TypeScript.

use std::path::{Component, Path, PathBuf};

use tree_sitter::Node;

use super::{
    Place,
    correct::{Wrong, only_file},
    exports::{Exports, children, quoted, text},
    of_itself, other_file,
};
use crate::syntax;

const ENDINGS: [&str; 11] = [
    "ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs", "mts", "cts", "d.mts", "d.cts",
];

/// Something that a file takes from another one.
struct Import {
    source: String,
    /// `import`, or `export` if the file only passes the names on.
    verb: &'static str,
    /// "default" for the default export.
    names: Vec<String>,
}

pub fn is_script(path: &Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| {
        matches!(
            ending.to_ascii_lowercase().as_str(),
            "js" | "mjs" | "cjs" | "jsx" | "ts" | "mts" | "cts" | "tsx"
        )
    })
}

/// Whether a file uses the imports and exports of the language, and not an older way.
pub fn is_module(path: &Path) -> bool {
    let content = std::fs::read(path).unwrap_or_default();
    let is_sign = |part: Node| matches!(part.kind(), "import_statement" | "export_statement");
    syntax::parse(path, &content)
        .is_some_and(|(tree, _)| children(tree.root_node()).into_iter().any(is_sign))
}

pub fn errors(root: &Path, path: &Path, content: &[u8]) -> Vec<String> {
    let Some(folder) = path.parent() else {
        return Vec::new();
    };
    let Some(imports) = imports(path, content) else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    for Import {
        source,
        verb,
        names,
    } in imports
    {
        let Some(target) = below(root, folder, &source) else {
            continue;
        };
        if !leads_somewhere(&target) {
            errors.push(format!("There is no file \"{source}\"."));
            continue;
        }
        let Some(exports) = Exports::of_any(&candidates(&target)) else {
            continue;
        };
        for name in names {
            if exports.has(&name) {
                continue;
            }
            let what = match name.as_str() {
                "default" => "has no default export".to_owned(),
                _ => format!("does not export {name}"),
            };
            let hint = match line_for(root, path, &target, &name) {
                Some((source, other)) => format!(
                    " {other} does. Take {name} out of that line, and add this one: \
                     {verb} {{ {name} }} from \"{source}\";"
                ),
                None if of_itself::is_itself(root, path, &source) => {
                    format!(" It is this file itself. Define {name} here, or take the import out.")
                }
                None => what_else(&exports),
            };
            errors.push(format!("\"{source}\" {what}.{hint}"));
        }
    }
    errors
}

/// The imports of files, not those of packages. `None` if the text cannot be read as code.
fn imports(path: &Path, content: &[u8]) -> Option<Vec<Import>> {
    let (tree, code) = syntax::parse(path, content)?;
    let mut imports = Vec::new();
    for statement in children(tree.root_node()) {
        let Some(source) = statement.child_by_field_name("source") else {
            continue;
        };
        let source = quoted(source, code);
        // What follows a question mark is for a build tool, which can make up files.
        if !source.starts_with('.') || source.contains(['?', '#', '\\', '!']) {
            continue;
        }
        let verb = match statement.kind() {
            "export_statement" => "export",
            _ => "import",
        };
        imports.push(Import {
            source,
            verb,
            names: names(statement, code),
        });
    }
    Some(imports)
}

/// The names that an import or an export takes from another file.
pub fn names(statement: Node, code: &str) -> Vec<String> {
    let parts = children(statement).into_iter();
    let names = parts.flat_map(|part| match part.kind() {
        "import_clause" => imported(part, code),
        "export_clause" => specified(part, code),
        _ => Vec::new(),
    });
    names.collect()
}

fn imported(clause: Node, code: &str) -> Vec<String> {
    let mut names = Vec::new();
    for part in children(clause) {
        match part.kind() {
            "identifier" => names.push("default".to_owned()),
            "named_imports" => names.extend(specified(part, code)),
            _ => {}
        }
    }
    names
}

/// The names between the braces, as the other file calls them.
fn specified(list: Node, code: &str) -> Vec<String> {
    let names = children(list).into_iter();
    names
        .filter_map(|part| part.child_by_field_name("name"))
        .map(|name| text(name, code).to_owned())
        .collect()
}

/// The path that an import names, without `..` in it. `None` if it leaves the project.
pub fn below(root: &Path, folder: &Path, source: &str) -> Option<PathBuf> {
    let mut path = folder.to_owned();
    for part in Path::new(source).components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                path.pop();
            }
            Component::Normal(part) => path.push(part),
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    path.starts_with(root).then_some(path)
}

/// Whether something is there that the import could mean. Tools have endings of their own, such as
/// `button.native.tsx`, so any will do.
pub fn leads_somewhere(target: &Path) -> bool {
    if target.exists() {
        return true;
    }
    let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
        return true;
    };
    let name = name.to_string_lossy();
    // TypeScript names the file that will be made out of the real one, or was.
    let stem = [".js", ".jsx", ".mjs", ".cjs", ".ts", ".tsx", ".mts", ".cts"]
        .iter()
        .find_map(|ending| name.strip_suffix(ending))
        .unwrap_or(&name);
    let Ok(entries) = folder.read_dir() else {
        return false;
    };
    entries.flatten().any(|entry| {
        let entry = entry.file_name();
        let entry = entry.to_string_lossy();
        entry
            .strip_prefix(stem)
            .is_some_and(|rest| rest.starts_with('.'))
    })
}

/// The files that an import can mean. More than one can be there, such as code and its types.
pub fn candidates(target: &Path) -> Vec<PathBuf> {
    let mut found = vec![target.to_owned()];
    for ending in ENDINGS {
        let mut name = target.as_os_str().to_owned();
        name.push(format!(".{ending}"));
        found.push(name.into());
        found.push(target.join(format!("index.{ending}")));
        if is_script(target) {
            found.push(target.with_extension(ending));
        }
    }
    found.retain(|path| path.is_file());
    found.sort();
    found.dedup();
    found
}

/// The file of the project that has a name. One next to `target` comes first.
pub fn file_with(root: &Path, target: &Path, name: &str) -> Option<String> {
    other_file(root, target, name, |path| makes(path, name))
}

fn makes(path: &Path, name: &str) -> bool {
    Exports::of(path).is_some_and(|exports| exports.makes(name))
}

/// The first name in a file that comes from the wrong place, if it is clear where it is. `is_sure` says so of the
/// file that has it.
pub fn wrong(
    root: &Path,
    path: &Path,
    is_sure: &dyn Fn(&Path) -> bool,
    (tree, code): (Node, &str),
) -> Option<Wrong> {
    children(tree).into_iter().find_map(|statement| {
        let from = statement.child_by_field_name("source")?;
        let source = quoted(from, code);
        let target = source
            .starts_with('.')
            .then(|| below(root, path.parent()?, &source))??;
        let known = Exports::of_any(&candidates(&target))?;
        let parts = children(statement);
        let list = parts.iter().find_map(|part| match part.kind() {
            "export_clause" => Some(*part),
            "import_clause" => {
                (children(*part).into_iter()).find(|part| part.kind() == "named_imports")
            }
            _ => None,
        })?;
        // What stands beside the braces, such as a default import, stays with its file.
        let is_alone = text(statement, code)
            .split_once('{')
            .is_some_and(|(before, _)| !before.contains(','));
        let names = children(list).into_iter();
        let names: Vec<Node> = names
            .filter(|part| part.child_by_field_name("name").is_some())
            .collect();
        names.iter().enumerate().find_map(|(at, node)| {
            let name = text(node.child_by_field_name("name")?, code);
            if name == "default" || known.has(name) {
                return None;
            }
            let file = only_file(root, path, &target, name, |file| makes(file, name))
                .filter(|file| is_sure(file))?;
            let source = source_of(path.parent()?, &file, &target)?;
            let written = text(from, code);
            let quote = &written[..1];
            let whole = text(statement, code);
            let verb = ["import type", "export type", "import", "export"]
                .into_iter()
                .find(|verb| whole.starts_with(verb))?;
            let end = if whole.ends_with(';') { ";" } else { "" };
            Some(Wrong {
                name: name.into(),
                line: format!(
                    "{verb} {{ {} }} from {quote}{source}{quote}{end}",
                    text(*node, code)
                ),
                source,
                from: from.start_byte() + 1..from.end_byte() - 1,
                names: names.iter().map(Node::byte_range).collect(),
                at,
                is_alone,
                statement: statement.byte_range(),
            })
        })
    })
}

/// Where a file can get a name that it uses without an import.
pub fn place_of(root: &Path, path: &Path, content: &[u8], name: &str) -> Option<Place> {
    let file = file_with(root, path, name)?;
    let imports = imports(path, content).unwrap_or_default();
    let like = imports.first().map(|import| import.source.as_str());
    let source = source_like(root, path, &root.join(&file), like)?;
    Some(Place {
        source: Some(source),
        file,
    })
}

/// How `path` can take a name from the file that has it, and which file that is. A small model that only
/// hears of the file writes the wrong line again.
fn line_for(root: &Path, path: &Path, target: &Path, name: &str) -> Option<(String, String)> {
    if name == "default" {
        return None;
    }
    let other = file_with(root, target, name).filter(|other| root.join(other) != path)?;
    let source = source_of(path.parent()?, &root.join(&other), target)?;
    Some((source, other))
}

/// How `path` writes an import of a file. `like` is another import of it, whose style it takes on.
pub fn source_like(root: &Path, path: &Path, file: &Path, like: Option<&str>) -> Option<String> {
    let folder = path.parent()?;
    let like = like
        .filter(|like| like.starts_with('.'))
        .and_then(|like| below(root, folder, like));
    let is_typed = matches!(path.extension()?.to_str()?, "ts" | "tsx" | "mts" | "cts");
    let like = like.unwrap_or_else(|| match is_typed {
        true => path.with_extension(""),
        false => path.to_owned(),
    });
    source_of(folder, file, &like)
}

/// The file of the project that an import in `folder` means.
pub fn file_of(root: &Path, folder: &Path, source: &str) -> Option<PathBuf> {
    let target = source
        .starts_with('.')
        .then(|| below(root, folder, source))??;
    candidates(&target).into_iter().next()
}

/// The way from a folder to a file, as an import writes it. The ending is there if the import of `like` had one.
pub fn source_of(folder: &Path, file: &Path, like: &Path) -> Option<String> {
    let shared = folder
        .components()
        .zip(file.components())
        .take_while(|(a, b)| a == b)
        .count();
    let up = folder.components().count() - shared;
    let mut parts = vec![".."; up];
    if up == 0 {
        parts.push(".");
    }
    for part in file.components().skip(shared) {
        parts.push(part.as_os_str().to_str()?);
    }
    let source = parts.join("/");
    let (stem, ending) = source.rsplit_once('.')?;
    let old = like.extension().and_then(|ending| ending.to_str());
    Some(match (old, ending) {
        _ if !is_script(like) => stem.into(),
        // TypeScript can name the file that will be made out of the real one.
        (Some(old @ ("js" | "jsx" | "mjs" | "cjs")), "ts" | "tsx" | "mts" | "cts") => {
            format!("{stem}.{old}")
        }
        _ => source,
    })
}

fn what_else(exports: &Exports) -> String {
    match exports.list() {
        Some(names) => format!(" It exports {names}."),
        None => " It exports nothing.".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::check;

    const MEAN: (&str, &str) = ("src/mean.js", "export function mean() {}\n");
    const MEDIAN: (&str, &str) = ("src/median.js", "export const median = 1, middle = 2;\n");

    #[test]
    fn a_name_from_the_wrong_file_is_found() {
        let text = "export { mean, median } from \"./src/mean.js\";\n";
        let error = check(&[MEAN, MEDIAN], "index.js", text).unwrap();
        assert!(
            error.contains("\"./src/mean.js\" does not export median. src/median.js does."),
            "{error}"
        );
        assert!(!error.contains("does not export mean"), "{error}");

        let text = "import { avg as mean } from './src/mean.js';\n";
        let error = check(&[MEAN], "index.js", text).unwrap();
        assert!(
            error.contains("does not export avg. It exports mean."),
            "{error}"
        );

        let text = "import mean from './src/mean';\n";
        let error = check(&[MEAN], "index.ts", text).unwrap();
        assert!(error.contains("has no default export"), "{error}");
    }

    #[test]
    fn the_right_line_is_shown() {
        let part = ("lib/deep/part.ts", "export const part = 1;\n");
        for (name, text, line) in [
            (
                "index.js",
                "export { median } from './src/mean.js';",
                "export { median } from \"./src/median.js\";",
            ),
            (
                "test/a.js",
                "import { median as m } from '../src/mean';",
                "import { median } from \"../src/median\";",
            ),
            (
                "src/a.ts",
                "import { part } from './mean.js';",
                "import { part } from \"../lib/deep/part.js\";",
            ),
        ] {
            let error = check(&[MEAN, MEDIAN, part], name, text).unwrap();
            assert!(error.contains(line), "{error}");
        }
    }

    #[test]
    fn a_name_that_was_not_passed_on_is_found() {
        let index = ("index.js", "export { mean } from './src/mean.js';\n");
        let text = "import { median } from '../index.js';\n";
        let error = check(&[MEAN, MEDIAN, index], "test/median.test.js", text).unwrap();
        assert!(
            error.contains("does not export median. src/median.js does."),
            "{error}"
        );
    }

    #[test]
    fn an_import_from_the_file_itself_is_named() {
        let text = "import { gone } from './shop.js';\nexport const cost = gone;\n";
        let error = check(&[("shop.js", "export const cost = 1;\n")], "shop.js", text).unwrap();
        assert!(
            error.contains("It is this file itself. Define gone here"),
            "{error}"
        );
    }

    #[test]
    fn a_file_that_is_not_there_is_found() {
        let text = "import '../src/men.js';\nimport { a } from './b/';\n";
        let error = check(&[MEAN], "test/a.js", text).unwrap();
        assert!(
            error.contains("There is no file \"../src/men.js\""),
            "{error}"
        );
        assert!(error.contains("There is no file \"./b/\""), "{error}");
    }

    #[test]
    fn right_imports_are_left_alone() {
        let files = [
            MEAN,
            MEDIAN,
            (
                "types.ts",
                "export interface A {}\nexport type B = A;\nexport enum C { D }\n",
            ),
            ("types2.d.ts", "export declare function odd(): void;\n"),
            (
                "all.ts",
                "export * from './types';\nexport * as inner from './types';\n",
            ),
            (
                "odd/index.tsx",
                "const a = 1;\nexport { a as b, a as default };\n",
            ),
            (
                "main.js",
                "class A {}\nexport default A;\nexport async function* go() {}\n",
            ),
            ("old.js", "module.exports = { a: 1 };\n"),
            ("parts.js", "export const { a, b } = make();\n"),
            ("button.native.tsx", "export const Button = 1;\n"),
            ("look.css", ""),
        ];
        for text in [
            "import { mean } from './src/mean.js';",
            "import { median, middle } from './src/median';",
            "import type { A } from './types.js';\nimport { type B, C } from './types';",
            "import { odd } from './types2';\nimport { odd as same } from './types2.ts';",
            "import { A, inner } from './all';",
            "import x, { b } from './odd';",
            "import A, { go } from './main';\nimport * as all from './main';",
            "import { a } from './old.js';",
            "import { a } from './parts.js';",
            "import { Button } from './button';",
            "import './look.css';\nimport text from './nothing.txt?raw';",
            "import React, { useState } from 'react';\nimport { a } from '@/nowhere';",
            "import { a } from '../../outside.js';",
        ] {
            assert_eq!(check(&files, "index.ts", text), None, "{text}");
        }
        assert_eq!(check(&files, "notes.md", "import a from './b';"), None);
    }
}

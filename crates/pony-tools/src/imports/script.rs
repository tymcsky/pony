//! The imports of JavaScript and TypeScript.

use std::path::{Component, Path, PathBuf};

use tree_sitter::Node;

use super::{
    exports::{Exports, children, quoted, text},
    other_file,
};
use crate::{paths, syntax};

const ENDINGS: [&str; 11] = [
    "ts", "tsx", "d.ts", "js", "jsx", "mjs", "cjs", "mts", "cts", "d.mts", "d.cts",
];

/// Something that a file takes from another one.
struct Import {
    source: String,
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

pub fn errors(root: &Path, path: &Path, content: &[u8]) -> Vec<String> {
    let Some(folder) = path.parent() else {
        return Vec::new();
    };
    let Some(imports) = imports(path, content) else {
        return Vec::new();
    };
    let mut errors = Vec::new();
    for Import { source, names } in imports {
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
            errors.push(format!(
                "\"{source}\" {what}.{}",
                hint(root, &target, &name, &exports)
            ));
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
        let mut names = Vec::new();
        for part in children(statement) {
            match part.kind() {
                "import_clause" => names.extend(imported(part, code)),
                "export_clause" => names.extend(specified(part, code)),
                _ => {}
            }
        }
        imports.push(Import { source, names });
    }
    Some(imports)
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
fn below(root: &Path, folder: &Path, source: &str) -> Option<PathBuf> {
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
fn leads_somewhere(target: &Path) -> bool {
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
fn candidates(target: &Path) -> Vec<PathBuf> {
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

/// The file of the project that exports a name. One next to `target` comes first.
pub fn file_with(root: &Path, target: &Path, name: &str) -> Option<String> {
    let has_name = |path: &Path| Exports::of(path).is_some_and(|exports| exports.has(name));
    other_file(root, target, name, has_name)
}

/// Says where the name is, or which ones there are.
fn hint(root: &Path, target: &Path, name: &str, exports: &Exports) -> String {
    if name != "default"
        && let Some(other) = file_with(root, target, name)
    {
        let target = paths::display(root, target).replace('\\', "/");
        return format!(" {other} does. Take it from there, or pass it on in {target} too.");
    }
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

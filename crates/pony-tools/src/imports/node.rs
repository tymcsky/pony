//! Code that Node cannot run in this project, because the model wrote it for another one: `require` in a project
//! of modules, and tests for Jest where there is no Jest. Small models do both out of habit.

mod expect;

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use serde_json::Value;
use tree_sitter::Node;

use super::{
    Correction,
    bindings::{self, Binding, DEFAULT},
    exports::{Exports, children, quoted, text},
    script, unimported,
};
use crate::{syntax, word};

/// What `node:test` has under the same names as other test programs.
const IN_NODE_TEST: [&str; 7] = [
    "after",
    "afterEach",
    "before",
    "beforeEach",
    "describe",
    "it",
    "test",
];
/// What `node:test` calls differently.
const OTHER_NAMES: [(&str, &str); 2] = [("afterAll", "after"), ("beforeAll", "before")];
/// Programs that give a test such names without an import.
const TEST_PROGRAMS: [&str; 9] = [
    "ava",
    "bun",
    "cypress",
    "jasmine",
    "jest",
    "karma",
    "mocha",
    "playwright",
    "vitest",
];

/// How Node runs the scripts of a folder.
struct Runs {
    has_modules: bool,
    has_test_program: bool,
    /// Whether the name of the file says that it holds tests.
    is_test: bool,
}

impl Runs {
    /// `None` if there is no `package.json`, so that the scripts may be for a page.
    fn of(root: &Path, path: &Path) -> Option<Self> {
        let ending = path.extension()?.to_str()?;
        if !matches!(ending, "js" | "mjs" | "cjs") {
            return None;
        }
        let folders = path.ancestors().skip(1).take_while(|f| f.starts_with(root));
        let files: Vec<PathBuf> = folders.map(|folder| folder.join("package.json")).collect();
        let texts = files
            .iter()
            .filter_map(|file| std::fs::read_to_string(file).ok());
        let texts: Vec<String> = texts.collect();
        let nearest: Value = serde_json::from_str(texts.first()?).ok()?;
        let is_named = |name: &&str| texts.iter().any(|text| text.contains(*name));
        let place = path.strip_prefix(root).ok()?.to_string_lossy();
        Some(Self {
            is_test: place.contains("test") || place.contains("spec"),
            has_modules: ending == "mjs" || (ending == "js" && nearest["type"] == "module"),
            has_test_program: TEST_PROGRAMS.iter().any(is_named),
        })
    }
}

/// Says what tests use that nothing defines here, if Pony cannot correct it.
pub fn errors(root: &Path, path: &Path, content: &[u8]) -> Vec<String> {
    let expects = || {
        let runs = Runs::of(root, path).filter(|runs| runs.is_test && !runs.has_test_program)?;
        let free = unimported::free(path, content, true)?;
        Some((runs, free.contains("expect")))
    };
    let Some((runs, true)) = expects() else {
        return Vec::new();
    };
    let import = assert_import(runs.has_modules);
    vec![format!(
        "expect is not defined, because this project has no Jest or a similar program. Add this line at the top: \
         {import} Then write assert.equal(a, b) for expect(a).toBe(b), assert.deepEqual(a, b) for \
         expect(a).toEqual(b), and assert.throws(f) for expect(f).toThrow()."
    )]
}

const ASSERT: &str = "node:assert/strict";

fn assert_import(has_modules: bool) -> String {
    match has_modules {
        true => format!("import assert from \"{ASSERT}\";"),
        false => format!("const assert = require(\"{ASSERT}\");"),
    }
}

/// Lets a script take what it needs in the way that Node knows here. `None` if there is nothing to correct.
pub fn correct(root: &Path, path: &Path, content: &[u8]) -> Option<Correction> {
    let runs = Runs::of(root, path)?;
    let mut code = std::str::from_utf8(content).ok()?.to_owned();
    let mut done = Vec::new();
    if runs.has_modules
        && let Some(new) = without_require(root, path, &code)
    {
        code = new;
        done.push(
            "This project has modules, so require is not defined, and import takes its place."
                .to_owned(),
        );
    }
    let free = unimported::free(path, code.as_bytes(), true).unwrap_or_default();
    let tests: BTreeSet<&str> = free.iter().map(String::as_str).collect();
    let imports = test_imports(&tests);
    if !runs.has_test_program && runs.is_test && !imports.is_empty() {
        code = with_test_imports(path, &code, &imports, runs.has_modules);
        done.push(format!(
            "This project has no Jest or a similar program, so {} now comes from node:test, which \
             is a part of Node and needs no installation.",
            imports
                .iter()
                .map(|binding| binding.local.as_str())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let is_checked = !runs.has_test_program && runs.is_test && free.contains("expect");
    if is_checked
        && (!word::has(&code, "assert") || code.contains("node:assert"))
        && let Some(new) = expect::replaced(path, &code)
    {
        code = match new.contains("node:assert") {
            true => new,
            false => with_assert(path, &new, runs.has_modules),
        };
        done.push(
            "expect is not defined for the same reason, so the checks use assert.".to_owned(),
        );
    }
    (!done.is_empty()).then(|| Correction {
        content: code.into_bytes(),
        note: format!(
            "[The file is written, and Pony has already corrected this in it: {} Leave it like this, and go \
             on.]\n",
            done.join(" ")
        ),
    })
}

fn with_assert(path: &Path, code: &str, has_modules: bool) -> String {
    if has_modules {
        let mut assert = Binding::new("assert", ASSERT.into(), "import");
        assert.remote = DEFAULT.into();
        return bindings::with(path, code, &assert, code);
    }
    let at = bindings::top(path, code);
    format!("{}{}\n{}", &code[..at], assert_import(false), &code[at..])
}

fn test_imports(free: &BTreeSet<&str>) -> Vec<Binding> {
    let from_test = |name: &str| Binding::new(name, "node:test".into(), "import");
    let same = IN_NODE_TEST.iter().filter(|name| free.contains(*name));
    let mut imports: Vec<Binding> = same.map(|name| from_test(name)).collect();
    let others = OTHER_NAMES.iter().filter(|(name, _)| free.contains(name));
    imports.extend(others.map(|(name, other)| {
        let mut new = from_test(name);
        new.remote = (*other).into();
        new
    }));
    imports
}

fn with_test_imports(path: &Path, code: &str, imports: &[Binding], has_modules: bool) -> String {
    if has_modules {
        return imports.iter().fold(code.to_owned(), |code, new| {
            bindings::with(path, &code, new, &code)
        });
    }
    let names: Vec<String> = imports
        .iter()
        .map(|new| match new.local == new.remote {
            true => new.local.clone(),
            false => format!("{}: {}", new.remote, new.local),
        })
        .collect();
    let line = format!(
        "const {{ {} }} = require(\"node:test\");\n",
        names.join(", ")
    );
    let at = bindings::top(path, code);
    format!("{}{line}{}", &code[..at], &code[at..])
}

/// The code with an `import` for each `require` at its top level. `None` if there is none, or the file makes a
/// `require` of its own.
fn without_require(root: &Path, path: &Path, code: &str) -> Option<String> {
    let (tree, _) = syntax::parse(path, code.as_bytes())?;
    if tree.root_node().has_error() || code.contains("createRequire") {
        return None;
    }
    let mut new = code.to_owned();
    // From the end, so that the places before stay right.
    for statement in children(tree.root_node()).into_iter().rev() {
        if let Some(line) = import_for(root, path, statement, code) {
            new.replace_range(statement.byte_range(), &line);
        }
    }
    (new != code).then_some(new)
}

fn import_for(root: &Path, path: &Path, statement: Node, code: &str) -> Option<String> {
    if !matches!(
        statement.kind(),
        "lexical_declaration" | "variable_declaration"
    ) {
        return None;
    }
    let [variable] = children(statement)[..] else {
        return None;
    };
    let call = variable.child_by_field_name("value")?;
    let is_require = call.kind() == "call_expression"
        && text(call.child_by_field_name("function")?, code) == "require";
    let argument = children(call.child_by_field_name("arguments")?)
        .into_iter()
        .next()?;
    if !is_require || argument.kind() != "string" {
        return None;
    }
    let name = variable.child_by_field_name("name")?;
    let written = quoted(argument, code);
    let quote = &text(argument, code)[..1];
    let wanted = match name.kind() {
        "object_pattern" => names_in(name, code)?,
        _ => Vec::new(),
    };
    let first = match wanted.first() {
        Some((remote, _)) => remote.as_str(),
        None => text(name, code),
    };
    let (source, file) = source(root, path, &written, Some(first));
    let what = match name.kind() {
        "identifier" => {
            let name = text(name, code);
            match file.and_then(|file| Exports::of(&file)) {
                // `const slug = require("./slug")` means the function, and not all that the file has.
                Some(exports) if !exports.has("default") && exports.has(name) => {
                    format!("{{ {name} }}")
                }
                Some(exports) if !exports.has("default") => format!("* as {name}"),
                _ => name.to_owned(),
            }
        }
        "object_pattern" => {
            let names = wanted.iter().map(|(remote, local)| match remote == local {
                true => remote.clone(),
                false => format!("{remote} as {local}"),
            });
            format!("{{ {} }}", names.collect::<Vec<_>>().join(", "))
        }
        _ => return None,
    };
    // Node wants to hear that it is data, and gives it only as a whole.
    let is_data = source.ends_with(".json");
    if is_data && name.kind() != "identifier" {
        return None;
    }
    let end = if is_data {
        " with { type: \"json\" }"
    } else {
        ""
    };
    Some(format!("import {what} from {quote}{source}{quote}{end};"))
}

/// The names in `{ a, b: c }`, each with the one that the file uses. `None` if there is more in it.
fn names_in(pattern: Node, code: &str) -> Option<Vec<(String, String)>> {
    let names = children(pattern).into_iter().map(|part| match part.kind() {
        "shorthand_property_identifier_pattern" => {
            let name = text(part, code).to_owned();
            Some((name.clone(), name))
        }
        "pair_pattern" => {
            let local = part.child_by_field_name("value")?;
            let remote = part.child_by_field_name("key")?;
            let is_plain = local.kind() == "identifier";
            is_plain.then(|| (text(remote, code).to_owned(), text(local, code).to_owned()))
        }
        _ => None,
    });
    names.collect()
}

/// How a module has to name a file: with its ending, and from its own folder. A path that leads nowhere is
/// corrected if only one file has the name that is taken from it.
fn source(
    root: &Path,
    path: &Path,
    written: &str,
    name: Option<&str>,
) -> (String, Option<PathBuf>) {
    let found = path
        .parent()
        .and_then(|folder| script::file_of(root, folder, written));
    let is_lost = found.is_none() && written.starts_with('.');
    let found = found.or_else(|| {
        let other = is_lost.then(|| script::file_with(root, path, name?))??;
        // Another file that happens to have the name is not meant.
        let stem = Path::new(written).file_stem();
        Some(root.join(other)).filter(|other| other.file_stem() == stem)
    });
    let source = found
        .as_ref()
        .and_then(|file| script::source_like(root, path, file, None));
    (source.unwrap_or_else(|| written.to_owned()), found)
}

#[cfg(test)]
mod tests {
    use super::{super::testing::project, *};

    const SLUG: (&str, &str) = ("src/slug.js", "export function slug() {}\n");
    const MODULES: (&str, &str) = ("package.json", "{ \"type\": \"module\" }");

    fn corrected(files: &[(&str, &str)], code: &str) -> Option<String> {
        let dir = project(files);
        let path = dir.path().join("test/slug.test.js");
        let correction = correct(dir.path(), &path, code.as_bytes())?;
        Some(String::from_utf8(correction.content).unwrap())
    }

    #[test]
    fn a_test_for_jest_runs_in_node() {
        let code = "const { slug } = require('./src/slug');\n\ndescribe('slug', () => {\n  test('a', () => \
                    slug('a'));\n});\n";
        assert_eq!(
            corrected(&[SLUG, MODULES], code).unwrap(),
            "import { slug } from '../src/slug.js';\nimport { describe, test } from 'node:test';\n\ndescribe('slug', \
             () => {\n  test('a', () => slug('a'));\n});\n"
        );
        let old = "const fs = require('fs');\nbeforeAll(() => {});\nit('a', () => {});\n";
        assert_eq!(
            corrected(&[("package.json", "{}")], old).unwrap(),
            "const { it, before: beforeAll } = require(\"node:test\");\nconst fs = require('fs');\nbeforeAll(() \
             => {});\nit('a', () => {});\n"
        );
    }

    #[test]
    fn checks_are_corrected_with_the_rest() {
        let code = "const slug = require('./src/slug');\nit('a', () => { expect(slug('A')).toBe('a'); });\n";
        assert_eq!(
            corrected(&[SLUG, MODULES], code).unwrap(),
            "import { slug } from '../src/slug.js';\nimport { it } from 'node:test';\nimport assert from \
             'node:assert/strict';\nit('a', () => { assert.equal(slug('A'), 'a'); });\n"
        );
    }

    #[test]
    fn requires_become_imports() {
        let code = "const fs = require(\"fs\"), a = 1;\nconst path = require(\"node:path\");\nconst { a: b } = \
                    require('x').y;\nconst all = require('../src/slug.js');\nconst { c: d, e } = require('x');\n";
        assert_eq!(
            corrected(&[SLUG, MODULES], code).unwrap(),
            "const fs = require(\"fs\"), a = 1;\nimport path from \"node:path\";\nconst { a: b } = \
             require('x').y;\nimport * as all from '../src/slug.js';\nimport { c as d, e } from 'x';\n"
        );
        assert_eq!(corrected(&[SLUG, ("package.json", "{}")], code), None);
        assert_eq!(corrected(&[SLUG], code), None);
    }

    #[test]
    fn data_is_imported_as_data() {
        let code = "const a = require('./a.json');\nconst { b } = require('./a.json');\n";
        assert_eq!(
            corrected(&[("test/a.json", "{}"), MODULES], code).unwrap(),
            "import a from './a.json' with { type: \"json\" };\nconst { b } = require('./a.json');\n"
        );
    }

    #[test]
    fn a_test_program_is_left_alone() {
        let code = "test('a', () => { expect(1).toHaveBeenCalled(); });\n";
        let jest = (
            "package.json",
            "{ \"devDependencies\": { \"jest\": \"1\" } }",
        );
        assert_eq!(corrected(&[jest], code), None);
        let found = |files: &[(&str, &str)]| {
            let dir = project(files);
            errors(dir.path(), &dir.path().join("a.test.js"), code.as_bytes()).len()
        };
        assert_eq!((found(&[jest]), found(&[MODULES]), found(&[])), (0, 1, 0));
    }
}

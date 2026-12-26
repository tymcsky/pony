//! The imports of Python. Those of packages are left alone, because nobody knows here what is installed.

use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

use tree_sitter::Node;

use super::{
    Place,
    correct::{Wrong, only_file},
    exports::{children, text},
    listed, other_file,
};
use crate::syntax;

/// A module that has one of these can get names while it runs.
const MAKES_NAMES: [&str; 8] = [
    "__getattr__",
    "globals()",
    "global ",
    "exec(",
    "setattr(",
    "sys.modules",
    "meta_path",
    "global_enum",
];

struct Import<'a> {
    /// The number of dots in front.
    dots: usize,
    parts: Vec<&'a str>,
    names: Vec<&'a str>,
}

/// The names in a module outside of its functions and classes.
#[derive(Default)]
struct Names {
    /// Every word. One of them may get a value in a way that is not worth following.
    mentioned: BTreeSet<String>,
    /// Those that surely are something to import.
    defined: BTreeSet<String>,
}

pub fn is_python(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ending| ending.eq_ignore_ascii_case("py"))
}

pub fn errors(root: &Path, path: &Path, content: &[u8]) -> Vec<String> {
    let (Some(folder), Some((tree, code))) = (path.parent(), syntax::parse(path, content)) else {
        return Vec::new();
    };
    let imports = children(tree.root_node()).into_iter();
    imports
        .filter(|statement| statement.kind() == "import_from_statement")
        .filter_map(|statement| read(statement, code))
        .flat_map(|import| import.errors(root, folder))
        .collect()
}

fn read<'a>(statement: Node, code: &'a str) -> Option<Import<'a>> {
    let module = statement.child_by_field_name("module_name")?;
    let written = text(module, code);
    let name = written.trim_start_matches('.');
    let mut cursor = statement.walk();
    let names = statement.children_by_field_name("name", &mut cursor);
    Some(Import {
        dots: written.len() - name.len(),
        parts: name
            .split('.')
            .map(str::trim)
            .filter(|part| !part.is_empty())
            .collect(),
        names: names
            .map(|name| text(name.child_by_field_name("name").unwrap_or(name), code))
            .collect(),
    })
}

impl Import<'_> {
    fn errors(&self, root: &Path, folder: &Path) -> Vec<String> {
        let written = format!("{}{}", ".".repeat(self.dots), self.parts.join("."));
        let Some(target) = self.target(root, folder) else {
            return Vec::new();
        };
        let Some(file) = module_file(&target) else {
            // It can also be a folder, or made in another language.
            let is_missing = self.dots > 0 && !self.parts.is_empty() && !has_any(&target);
            return match is_missing {
                true => vec![format!("There is no module \"{written}\".")],
                false => Vec::new(),
            };
        };
        let Some(names) = Names::of(&file) else {
            return Vec::new();
        };
        let is_package = file.parent() == Some(target.as_path());
        let is_there = |name: &str| {
            name.starts_with("__")
                || names.mentioned.contains(name)
                || (is_package && has_any(&target.join(name)))
        };
        let missing = self.names.iter().filter(|name| !is_there(name));
        missing
            .map(|name| {
                let hint = match file_with(root, &file, name) {
                    Some(other) => match self.beside(&file, &root.join(&other)) {
                        Some(module) => format!(
                            " {other} does. Take {name} out of that line, and add this one: \
                             from {module} import {name}"
                        ),
                        None => format!(" {other} does. Take it from there."),
                    },
                    None => what_else(&names),
                };
                format!("\"{written}\" does not define {name}.{hint}")
            })
            .collect()
    }

    /// The name of a module next to the one that this import means. Elsewhere it depends on how the program
    /// is started.
    fn beside(&self, file: &Path, other: &Path) -> Option<String> {
        let is_beside = file.parent() == other.parent() && module_name(file)? != "__init__";
        let (_, folders) = self.parts.split_last()?;
        let other = module_name(other).filter(|name| is_beside && *name != "__init__")?;
        let parts: Vec<&str> = folders.iter().copied().chain([other]).collect();
        Some(format!("{}{}", ".".repeat(self.dots), parts.join(".")))
    }

    /// Where the module is, without an ending. `None` if it is outside of the project, or in a package.
    fn target(&self, root: &Path, folder: &Path) -> Option<PathBuf> {
        let below = |base: &Path| base.join(self.parts.iter().collect::<PathBuf>());
        if self.dots > 0 {
            let base = folder.ancestors().nth(self.dots - 1)?;
            return base.starts_with(root).then(|| below(base));
        }
        // Inside of a package, a name without dots does not mean the file next to it.
        let beside = (!folder.join("__init__.py").exists()).then(|| folder.to_owned());
        let bases = beside
            .into_iter()
            .chain([root.to_owned(), root.join("src")]);
        let mut targets = bases.map(|base| below(&base));
        targets.find(|target| module_file(target).is_some())
    }
}

/// The file of the project that a module name in a file of `folder` means.
pub fn file_of(root: &Path, folder: &Path, source: &str) -> Option<PathBuf> {
    let name = source.trim_start_matches('.');
    let import = Import {
        dots: source.len() - name.len(),
        parts: name.split('.').filter(|part| !part.is_empty()).collect(),
        names: Vec::new(),
    };
    module_file(&import.target(root, folder)?)
}

/// How `path` names the module of a file. `like` is how it named another one.
pub fn source_of(
    root: &Path,
    path: &Path,
    target: &Path,
    like: Option<(&str, &Path)>,
) -> Option<String> {
    let name = module_name(target)?;
    let is_folder = name == "__init__";
    if !is_folder
        && let Some((source, old)) = like
        && old.parent() == target.parent()
        && let Some(before) = source.strip_suffix(module_name(old)?)
    {
        return Some(format!("{before}{name}"));
    }
    let (folder, place) = (path.parent()?, target.parent()?);
    let is_package = |folder: &Path| folder.join("__init__.py").exists();
    if folder == place && is_folder {
        return Some(".".into());
    }
    if folder == place {
        let dot = if is_package(folder) { "." } else { "" };
        return Some(format!("{dot}{name}"));
    }
    let base = root.join("src");
    let base = if place.starts_with(&base) {
        &base
    } else {
        root
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in place.strip_prefix(base).ok()?.components() {
        parts.push(part.as_os_str().to_str()?);
    }
    if !is_folder {
        parts.push(name);
    }
    (!parts.is_empty()).then(|| parts.join("."))
}

fn module_name(file: &Path) -> Option<&str> {
    file.file_stem()?.to_str()
}

fn module_file(target: &Path) -> Option<PathBuf> {
    let files = [
        target.with_added_extension("py"),
        target.join("__init__.py"),
    ];
    files.into_iter().find(|file| file.is_file())
}

/// Whether there is a folder or a file with this name and any ending.
fn has_any(target: &Path) -> bool {
    let (Some(folder), Some(name)) = (target.parent(), target.file_name()) else {
        return true;
    };
    let name = name.to_string_lossy();
    let Ok(entries) = folder.read_dir() else {
        return false;
    };
    entries.flatten().any(|entry| {
        let entry = entry.file_name();
        let entry = entry.to_string_lossy();
        entry
            .strip_prefix(&*name)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

impl Names {
    /// `None` if they cannot be known without running the module.
    fn of(file: &Path) -> Option<Self> {
        if file.metadata().ok()?.len() > syntax::MAX_BYTES as u64 {
            return None;
        }
        let content = std::fs::read(file).ok()?;
        let (tree, code) = syntax::parse(file, &content)?;
        if tree.root_node().has_error() || makes_names(code) {
            return None;
        }
        let mut names = Self::default();
        let mut left = vec![tree.root_node()];
        while let Some(node) = left.pop() {
            match node.kind() {
                "wildcard_import" => return None,
                "function_definition" | "class_definition" => {
                    let name = text(node.child_by_field_name("name")?, code);
                    names.defined.insert(name.to_owned());
                    names.mentioned.insert(name.to_owned());
                }
                "identifier" => {
                    names.mentioned.insert(text(node, code).to_owned());
                }
                _ => left.extend(children(node)),
            }
        }
        Some(names)
    }
}

/// The file of the project that defines a name. One next to `file` comes first.
pub fn file_with(root: &Path, file: &Path, name: &str) -> Option<String> {
    other_file(root, file, name, |path| defines(path, name))
}

/// Where a file can get a name that it uses without an import. Which line does that is only certain for a file
/// next to it.
pub fn place_of(root: &Path, path: &Path, name: &str) -> Option<Place> {
    let file = file_with(root, path, name)?;
    let (folder, other) = (path.parent()?, root.join(&file));
    let dot = match folder.join("__init__.py").exists() {
        true => ".",
        false => "",
    };
    let module = module_name(&other)
        .filter(|module| other.parent() == Some(folder) && *module != "__init__");
    Some(Place {
        line: module.map(|module| format!("from {dot}{module} import {name}")),
        file,
    })
}

/// Whether a module can have names that are not in its text.
pub fn makes_names(code: &str) -> bool {
    MAKES_NAMES.iter().any(|sign| code.contains(sign))
}

fn defines(path: &Path, name: &str) -> bool {
    Names::of(path).is_some_and(|names| names.defined.contains(name))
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
        if statement.kind() != "import_from_statement" {
            return None;
        }
        let import = read(statement, code)?;
        let target = import.target(root, path.parent()?)?;
        let file = module_file(&target)?;
        // A package can have the name in a file of its own.
        let known = Names::of(&file).filter(|_| module_name(&file) != Some("__init__"))?;
        let mut cursor = statement.walk();
        let names = statement.children_by_field_name("name", &mut cursor);
        let ranges = names.map(|name| name.byte_range()).collect::<Vec<_>>();
        import.names.iter().enumerate().find_map(|(at, name)| {
            if name.starts_with("__") || known.mentioned.contains(*name) {
                return None;
            }
            let other = only_file(root, path, &file, name, |file| defines(file, name))
                .filter(|file| is_sure(file))?;
            let source = import.beside(&file, &other)?;
            Some(Wrong {
                name: (*name).into(),
                line: format!("from {source} import {}", &code[ranges[at].clone()]),
                source,
                from: statement.child_by_field_name("module_name")?.byte_range(),
                names: ranges.clone(),
                at,
                is_alone: true,
                statement: statement.byte_range(),
            })
        })
    })
}

fn what_else(names: &Names) -> String {
    match listed(names.defined.iter()) {
        Some(names) => format!(" It defines {names}."),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::check;

    const FILES: [(&str, &str); 7] = [
        (
            "stats.py",
            "import os\nLIMIT, _x = 1, 2\ndef mean(numbers):\n    inner = 1\n",
        ),
        (
            "median.py",
            "try:\n    from fast import median\nexcept ImportError:\n    def median(): pass\n",
        ),
        ("shop/__init__.py", ""),
        ("shop/types.py", "class Cart: pass\n"),
        ("shop/prices.py", "PRICE = 1\n"),
        ("shop/late.py", "def __getattr__(name): return 1\n"),
        ("src/tools/__init__.py", "from .text import *\n"),
    ];

    #[test]
    fn names_that_nobody_defines_are_found() {
        for (name, code, expected) in [
            (
                "a.py",
                "from stats import mean, median\n",
                "\"stats\" does not define median. median.py does. Take median out of that line, and add \
                 this one: from median import median",
            ),
            (
                "tests/test_a.py",
                "from shop.prices import Cart\n",
                "\"shop.prices\" does not define Cart. shop/types.py does. Take Cart out of that line, and add \
                 this one: from shop.types import Cart",
            ),
            (
                "a.py",
                "from stats import (avg as mean)\n",
                "does not define avg. It defines mean.",
            ),
            (
                "tests/test_a.py",
                "from shop.types import Basket\n",
                "\"shop.types\" does not define Basket. It defines Cart.",
            ),
            (
                "shop/a.py",
                "from .typs import Cart\n",
                "There is no module \".typs\".",
            ),
            (
                "shop/a.py",
                "from . import typs\n",
                "\".\" does not define typs.",
            ),
        ] {
            let error = check(&FILES, name, code).unwrap_or_default();
            assert!(error.contains(expected), "{code}{error}");
        }
    }

    #[test]
    fn right_imports_are_left_alone() {
        for (name, code) in [
            (
                "a.py",
                "from stats import mean, LIMIT, os, __name__\nfrom median import median\n",
            ),
            (
                "a.py",
                "from numpy import array\nfrom os.path import join\nimport nowhere\n",
            ),
            (
                "a.py",
                "from shop import types, late\nfrom shop.late import anything\n",
            ),
            ("a.py", "from tools import whatever\nfrom stats import *\n"),
            (
                "shop/a.py",
                "from types import SimpleNamespace\nfrom .types import Cart\nfrom . import types\n",
            ),
            (
                "shop/a.py",
                "from ..stats import mean\nfrom ....outside import a\n",
            ),
            (
                "a.py",
                "try:\n    from stats import median\nexcept ImportError:\n    pass\n",
            ),
        ] {
            assert_eq!(check(&FILES, name, code), None, "{code}");
        }
    }
}

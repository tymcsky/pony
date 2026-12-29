//! Takes a name from the right file, if there is only one that has it. Some small models see the right line, and
//! write the wrong one again and again.

use std::{
    ops::Range,
    path::{Path, PathBuf},
};

use super::{
    MAX_SHOWN,
    exports::{children, text},
    files_with, python, script,
};
use crate::syntax;

/// A name that an import takes from the wrong file. The ranges are bytes in the text.
pub struct Wrong {
    pub name: String,
    /// Where it is, as an import writes it.
    pub source: String,
    /// The import that is right.
    pub line: String,
    /// Where the wrong import names its file.
    pub from: Range<usize>,
    /// The names of the import. The wrong one is at `at`.
    pub names: Vec<Range<usize>>,
    pub at: usize,
    /// Whether the import takes nothing beside these names.
    pub is_alone: bool,
    /// The whole import.
    pub statement: Range<usize>,
}

pub struct Correction {
    pub content: Vec<u8>,
    /// What was corrected, for the model.
    pub note: String,
}

/// The content of a file with the right imports. `None` if there is nothing to correct, or it is not clear how.
/// `is_sure` says whether a file is the one that the model means.
pub fn correct(
    root: &Path,
    path: &Path,
    content: &[u8],
    is_sure: &dyn Fn(&Path) -> bool,
) -> Option<Correction> {
    let find = match () {
        () if script::is_script(path) => script::wrong,
        () if python::is_python(path) => python::wrong,
        () => return None,
    };
    let mut content = content.to_vec();
    let mut moved = Vec::new();
    while moved.len() < MAX_SHOWN {
        let (tree, code) = syntax::parse(path, &content)?;
        if tree.root_node().has_error() {
            break;
        }
        let Some(wrong) = find(root, path, is_sure, (tree.root_node(), code)) else {
            break;
        };
        // The model may have added the right line, and left the wrong one as it was.
        let is_there = children(tree.root_node())
            .into_iter()
            .any(|other| other.byte_range() != wrong.statement && takes(text(other, code), &wrong));
        content = wrong.corrected(code, is_there).into_bytes();
        moved.push(format!("{} from \"{}\"", wrong.name, wrong.source));
    }
    (!moved.is_empty()).then(|| Correction {
        content,
        note: format!(
            "[The import that you wrote led nowhere, so it was corrected for you. Now it takes {}. Leave it \
             like this, and go on.]\n",
            moved.join(" and ")
        ),
    })
}

impl Wrong {
    fn corrected(&self, code: &str, is_there: bool) -> String {
        let is_only = self.names.len() == 1 && self.is_alone;
        if is_only && is_there {
            let after = &code[self.statement.end..];
            let after = after.strip_prefix('\r').unwrap_or(after);
            let after = after.strip_prefix('\n').unwrap_or(after);
            return format!("{}{after}", &code[..self.statement.start]);
        }
        if is_only {
            let (before, after) = (&code[..self.from.start], &code[self.from.end..]);
            return format!("{before}{}{after}", self.source);
        }
        let name = &self.names[self.at];
        let taken = match (self.names.get(self.at + 1), self.at.checked_sub(1)) {
            (Some(next), _) => name.start..next.start,
            (None, Some(before)) => self.names[before].end..name.end,
            (None, None) => name.clone(),
        };
        let (line_end, line) = match (is_there, code.contains("\r\n")) {
            (true, _) => ("", ""),
            (false, true) => ("\r\n", &*self.line),
            (false, false) => ("\n", &*self.line),
        };
        [
            &code[..taken.start],
            &code[taken.end..self.statement.end],
            line_end,
            line,
            &code[self.statement.end..],
        ]
        .concat()
    }
}

/// Whether a statement already takes the name from the right file.
fn takes(statement: &str, wrong: &Wrong) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || "_$".contains(c);
    let mut words = statement.split(|c: char| !is_word(c));
    let mut sources = statement.split(|c: char| c.is_whitespace() || "'\";".contains(c));
    // An import does not pass the name on, as an export does.
    statement.split_whitespace().next() == wrong.line.split_whitespace().next()
        && words.any(|word| word == wrong.name)
        && sources.any(|source| source == wrong.source)
}

/// The file that has a name, if there is no second one. `path` is the file with the import, which has the name
/// too if it passes it on.
pub fn only_file(
    root: &Path,
    path: &Path,
    beside: &Path,
    name: &str,
    has_name: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    let mut only = None;
    for file in files_with(root, beside, name) {
        let is_known = file == path || only.as_ref() == Some(&file);
        if is_known || !has_name(&file) {
            continue;
        }
        if only.replace(file).is_some() {
            return None;
        }
    }
    only
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corrected(files: &[(&str, &str)], name: &str, text: &str) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        for (name, text) in files.iter().chain([&(name, text)]) {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let correction = correct(dir.path(), &dir.path().join(name), text.as_bytes(), &|_| {
            true
        })?;
        Some(String::from_utf8(correction.content).unwrap())
    }

    const SCRIPTS: [(&str, &str); 4] = [
        // A mistake of the same kind, which must not count as a second place.
        (
            "src/index.js",
            "export { mean, median } from './src/mean.js';\n",
        ),
        ("src/mean.js", "export function mean() {}\n"),
        ("src/median.js", "export const median = 1;\n"),
        ("src/mode.js", "export const mode = 1, extra = 2;\n"),
    ];

    #[test]
    fn a_script_takes_a_name_from_the_right_file() {
        for (text, expected) in [
            (
                "export { mean, median } from './src/mean.js';\ngo();\n",
                "export { mean } from './src/mean.js';\nexport { median } from './src/median.js';\ngo();\n",
            ),
            (
                "import { median as m, mode, mean } from \"./src/mean\"\n",
                "import { mean } from \"./src/mean\"\nimport { mode } from \"./src/mode\"\n\
                 import { median as m } from \"./src/median\"\n",
            ),
            (
                "import { median } from './src/mean.js';",
                "import { median } from './src/median.js';",
            ),
        ] {
            assert_eq!(
                corrected(&SCRIPTS, "index.js", text).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn a_right_line_that_is_there_does_not_come_twice() {
        let right = "export { median } from './src/median.js';\n";
        for (wrong, expected) in [
            (
                "export { mean, median } from './src/mean.js';\n",
                "export { mean } from './src/mean.js';\n",
            ),
            ("export { median } from './src/mean.js';\n", ""),
            (
                "import { median } from './src/mean.js';\n",
                "import { median } from './src/median.js';\n",
            ),
        ] {
            let text = format!("{wrong}{right}");
            let expected = format!("{expected}{right}");
            assert_eq!(corrected(&SCRIPTS, "index.js", &text), Some(expected));
        }
    }

    #[test]
    fn python_takes_a_name_from_the_right_module() {
        let files = [
            ("mean.py", "def mean(): pass\n"),
            ("median.py", "def median(): pass\n"),
        ];
        for (text, expected) in [
            (
                "from mean import mean, median as m\n",
                "from mean import mean\nfrom median import median as m\n",
            ),
            ("from mean import median\n", "from median import median\n"),
        ] {
            assert_eq!(
                corrected(&files, "main.py", text).as_deref(),
                Some(expected)
            );
        }
    }

    #[test]
    fn what_is_not_clear_stays() {
        let second = ("lib/median.js", "export const median = 2;\n");
        let files = [SCRIPTS[1], SCRIPTS[2], second];
        for text in [
            "import { median } from './src/mean.js';",
            "import { mean } from './src/mean.js';",
            "import { nothing } from './src/mean.js';",
            "import { median } from './src/mean.js'; f(;",
        ] {
            assert_eq!(corrected(&files, "index.js", text), None, "{text}");
        }
    }
}

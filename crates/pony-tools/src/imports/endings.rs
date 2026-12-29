//! Adds the ending to imports of JavaScript files. Node finds `./cart.js` for `require('./cart')`, but not for
//! `import`. Small models have seen more code for tools that do without the ending.

use std::path::{Path, PathBuf};

use super::{
    Correction, MAX_FILES,
    exports::{children, quoted},
    script::{self, below},
};
use crate::{search, syntax};

const ENDINGS: [&str; 2] = ["js", "mjs"];

/// Adds the endings that a file needs, unless the files of this project do without them. Tools such as bundlers
/// make that work.
pub fn correct(root: &Path, path: &Path, content: &[u8]) -> Option<Correction> {
    let (code, done) = with_endings(root, path, content)?;
    // This file counts as it was before.
    let mut files = search::walk(root)
        .take(MAX_FILES)
        .filter(|file| script::is_script(file));
    let does_without = |file: PathBuf| {
        let content = std::fs::read(&file).unwrap_or_default();
        let has_import = content.windows(6).any(|part| part == b"import");
        has_import && with_endings(root, &file, &content).is_some()
    };
    if files.any(does_without) {
        return None;
    }
    Some(Correction {
        content: code.into_bytes(),
        note: format!(
            "[Node needs the ending of the file in an import, so Pony added it: {}. Leave it like this, and go \
             on.]\n",
            done.join(", ")
        ),
    })
}

/// The code with all endings, and the sources that got one. `None` if none is missing.
fn with_endings(root: &Path, path: &Path, content: &[u8]) -> Option<(String, Vec<String>)> {
    let folder = path.parent().filter(|_| is_plain(path))?;
    let (tree, code) = syntax::parse(path, content)?;
    let mut code = code.to_owned();
    let mut done = Vec::new();
    // From the end, so that the places before stay right.
    for statement in children(tree.root_node()).into_iter().rev() {
        let Some(from) = statement.child_by_field_name("source") else {
            continue;
        };
        if let Some(new) = whole(root, folder, &quoted(from, &code)) {
            code.replace_range(from.start_byte() + 1..from.end_byte() - 1, &new);
            done.push(new);
        }
    }
    done.reverse();
    (!done.is_empty()).then_some((code, done))
}

/// Other kinds of files go through a tool before they run, and that one has its own rules.
fn is_plain(path: &Path) -> bool {
    let ending = path.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| ENDINGS.contains(&ending))
}

/// The source with its ending, if only that is missing.
fn whole(root: &Path, folder: &Path, source: &str) -> Option<String> {
    if !source.starts_with("./") && !source.starts_with("../") {
        return None;
    }
    let target = below(root, folder, source)?;
    let is_there = |source: &String| below(root, folder, source).is_some_and(|file| file.is_file());
    if target.exists() {
        return None;
    }
    let mut found = ENDINGS
        .iter()
        .map(|ending| format!("{source}.{ending}"))
        .filter(is_there);
    found.next().filter(|_| found.next().is_none())
}

/// The same for the code in a command, such as `node -e "import { sum } from './cart'"`.
pub fn in_code(root: &Path, folder: &Path, code: &str) -> Option<String> {
    let mut new = String::with_capacity(code.len() + 8);
    let mut rest = code;
    while let Some(at) = rest.find("from") {
        let (before, after) = rest.split_at(at + "from".len());
        new.push_str(before);
        rest = after;
        let start = after.len() - after.trim_start_matches([' ', '\\']).len();
        let Some(quote) = after[start..].chars().next().filter(|c| "'\"".contains(*c)) else {
            continue;
        };
        let source = &after[start + 1..];
        let Some(end) = source.find([quote, '\\', '\n']) else {
            continue;
        };
        if let Some(whole) = whole(root, folder, &source[..end]) {
            new.push_str(&after[..=start]);
            new.push_str(&whole);
            rest = &source[end..];
        }
    }
    new.push_str(rest);
    (new != code).then_some(new)
}

#[cfg(test)]
mod tests {
    use super::{super::testing::project, *};

    const CART: (&str, &str) = ("cart.js", "export const sum = 1;\n");

    fn corrected(files: &[(&str, &str)], name: &str, text: &str) -> Option<String> {
        let dir = project(files);
        let new = correct(dir.path(), &dir.path().join(name), text.as_bytes())?;
        Some(String::from_utf8(new.content).unwrap())
    }

    #[test]
    fn a_missing_ending_is_added() {
        let text = "import { sum } from '../cart';\nexport { sum } from \"../cart\";\nimport fs from 'fs';\n";
        let expected = "import { sum } from '../cart.js';\nexport { sum } from \"../cart.js\";\nimport fs from 'fs';\n";
        let other = (
            "shop.js",
            "import { sum } from './cart.js';\nimport { x } from './new';\n",
        );
        let new = corrected(&[CART, other], "test/cart.test.js", text);
        assert_eq!(new.as_deref(), Some(expected));
    }

    #[test]
    fn a_project_without_endings_stays_as_it_is() {
        let text = "import { sum } from './cart';\n";
        assert_eq!(corrected(&[CART, ("shop.js", text)], "new.js", text), None);
        assert_eq!(corrected(&[CART], "new.ts", text), None);
        assert_eq!(corrected(&[("cart.ts", CART.1)], "new.js", text), None);
        let both = [CART, ("cart.mjs", CART.1)];
        assert_eq!(corrected(&both, "new.js", text), None);
    }

    #[test]
    fn the_code_of_a_command_gets_endings_too() {
        let dir = project(&[CART]);
        let new = |code: &str| in_code(dir.path(), dir.path(), code);
        assert_eq!(
            new("import { sum } from './cart'; console.log(sum)").as_deref(),
            Some("import { sum } from './cart.js'; console.log(sum)")
        );
        assert_eq!(
            new(r#"import { sum } from \"./cart\";"#).as_deref(),
            Some(r#"import { sum } from \"./cart.js\";"#)
        );
        assert_eq!(
            new("import { sum } from './cart.js'; Array.from('./x')"),
            None
        );
        assert_eq!(new("const { sum } = require('./cart'); // from"), None);
    }
}

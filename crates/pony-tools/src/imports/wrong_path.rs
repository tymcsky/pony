//! Corrects imports of JavaScript and TypeScript that have the right file, but the wrong way to it. Small models
//! often write the way from the folder of the project, as `./src/a.js` in `test/a.test.js`.

use std::path::{Path, PathBuf};

use super::{
    Correction, MAX_FILES,
    exports::{Exports, children, quoted},
    script,
};
use crate::{search, syntax};

/// The content of a file with the right ways. `is_sure` says whether a file is the one that the model means, for
/// ways that are not clear enough by themselves. `None` if there is nothing to correct.
pub fn correct(
    root: &Path,
    path: &Path,
    content: &[u8],
    is_sure: &dyn Fn(&Path) -> bool,
) -> Option<Correction> {
    let folder = path.parent().filter(|_| script::is_script(path))?;
    let (tree, code) = syntax::parse(path, content)?;
    if tree.root_node().has_error() {
        return None;
    }
    let mut code = code.to_owned();
    let mut done = Vec::new();
    // From the end, so that the places before stay right.
    for statement in children(tree.root_node()).into_iter().rev() {
        let Some(from) = statement.child_by_field_name("source") else {
            continue;
        };
        let old = quoted(from, &code);
        let target = script::below(root, folder, &old);
        if !old.starts_with('.') || target.as_deref().is_some_and(script::leads_somewhere) {
            continue;
        }
        let Some(file) = meant(root, &old, is_sure).filter(|file| file != path) else {
            continue;
        };
        let names = script::names(statement, &code);
        let has_all = |exports: Exports| names.iter().all(|name| exports.has(name));
        if !Exports::of(&file).is_some_and(has_all) {
            continue;
        }
        let Some(new) = script::source_of(folder, &file, Path::new(&old)) else {
            continue;
        };
        code.replace_range(from.start_byte() + 1..from.end_byte() - 1, &new);
        done.push(format!("\"{new}\" instead of \"{old}\""));
    }
    done.reverse();
    (!done.is_empty()).then(|| Correction {
        content: code.into_bytes(),
        note: format!(
            "[An import has to say the way from the folder of this file, so Pony corrected it. It is now {}. \
             Leave it like this, and go on.]\n",
            done.join(" and ")
        ),
    })
}

/// The only file that an import with a wrong way can mean.
fn meant(root: &Path, source: &str, is_sure: &dyn Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut rest = source;
    while let Some(shorter) = (rest.strip_prefix("./")).or_else(|| rest.strip_prefix("../")) {
        rest = shorter;
    }
    if rest.starts_with('.') || rest.is_empty() {
        return None;
    }
    // A folder makes it clear that this is the way from the top. Without one, the model may be about to write
    // a file with this name.
    if let Some(file) = script::candidates(&root.join(rest)).into_iter().next() {
        return (rest.contains('/') || is_sure(&file)).then_some(file);
    }
    let wanted = Path::new(rest).with_extension("");
    let mut files = search::walk(root)
        .take(MAX_FILES)
        .filter(|file| script::is_script(file) && file.with_extension("").ends_with(&wanted));
    match (files.next(), files.next()) {
        (Some(file), None) => is_sure(&file).then_some(file),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{super::testing::project, *};

    const FILES: [(&str, &str); 4] = [
        ("src/slug.js", "export function slug() {}\n"),
        ("src/a/part.ts", "export const part = 1;\n"),
        ("src/b/twice.js", "export const twice = 1;\n"),
        ("src/c/twice.js", "export const twice = 1;\n"),
    ];

    fn corrected(name: &str, code: &str, is_sure: bool) -> Option<String> {
        let dir = project(&FILES);
        let path = dir.path().join(name);
        let done = correct(dir.path(), &path, code.as_bytes(), &|_| is_sure)?;
        Some(String::from_utf8(done.content).unwrap())
    }

    #[test]
    fn the_way_from_the_top_is_corrected() {
        for (name, wrong, right) in [
            ("test/a.js", "./src/slug.js", "../src/slug.js"),
            ("test/deep/a.js", "../src/slug", "../../src/slug"),
            ("src/a/b.ts", "./src/a/part", "./part"),
            ("test/a.js", "../../src/slug.js", "../src/slug.js"),
        ] {
            let what = if wrong.contains("part") {
                "part"
            } else {
                "slug"
            };
            let code = |source| format!("import {{ {what} }} from '{source}';\n{what}();\n");
            let result = corrected(name, &code(wrong), false);
            assert_eq!(result, Some(code(right)), "{name}");
        }
    }

    #[test]
    fn another_file_with_that_name_is_taken_if_it_is_sure() {
        let code = "import { slug } from \"../slug.js\";\n";
        assert_eq!(corrected("test/a.js", code, false), None);
        let right = "import { slug } from \"../src/slug.js\";\n";
        assert_eq!(corrected("test/a.js", code, true).as_deref(), Some(right));
        // There are two of them.
        let code = "import { twice } from \"./twice.js\";\n";
        assert_eq!(corrected("test/a.js", code, true), None);
    }

    #[test]
    fn an_import_that_is_right_or_means_something_else_stays() {
        for code in [
            "import { slug } from \"../src/slug.js\";\n",
            "import { other } from \"./src/slug.js\";\n",
            "import { slug } from \"slug\";\n",
            "import { slug } from \"./src/none.js\";\n",
        ] {
            assert_eq!(corrected("test/a.js", code, true), None, "{code}");
        }
    }
}

//! Names mistakes in a file right after a change, and again after each further one until they are gone.

use std::path::Path;

use super::{copied, last_brackets, line_breaks, lost_signs, taken_out};
use crate::{
    ToolContext,
    imports::{self, Correction},
    paths, syntax,
};

const STILL: &str = "[This was wrong before too, and this change did not correct it.]\n";

/// What the model has to correct in a file that it just wrote. A mistake that was there before it touched the
/// file is left alone, because the code may be right and the check wrong.
pub fn note(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    taken_out::remember(context, path, before);
    let mut broken = context.broken.lock().unwrap();
    let was_broken = broken.contains(path);
    let before = before.filter(|_| !was_broken);
    let errors = new_errors(context, path, before, after);
    let taken_out = match &errors {
        Some(_) => Vec::new(),
        None => taken_out::still_used(context, path, after),
    };
    // What was in this file before belongs there, even if another one has it for itself.
    let errors = errors.or_else(|| match taken_out.is_empty() {
        true => hidden(context, path, before, after),
        false => None,
    });
    match errors.is_some() || !taken_out.is_empty() {
        true => broken.insert(path.into()),
        false => broken.remove(path),
    };
    let errors = errors.or_else(|| {
        // The lines that use these are in the result already.
        let named = context.gone.lock().unwrap();
        let others = taken_out.into_iter();
        taken_out::note(others.filter(|(name, _)| !named.contains(name)).collect())
    });
    let again = if was_broken { STILL } else { "" };
    errors.map(|errors| format!("{errors}{again}"))
}

/// All that is wrong in a file with this content.
fn errors(context: &ToolContext, path: &Path, content: &[u8]) -> Option<String> {
    new_errors(context, path, None, content)
        .or_else(|| taken_out::note(taken_out::still_used(context, path, content)))
        .or_else(|| hidden(context, path, None, content))
}

/// What a file uses and another one keeps for itself. In the middle of a move, the rest of the move brings it.
fn hidden(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    let note = imports::new_hidden(&context.root, path, before, after)?;
    (!copied::is_half(context, path, after)).then_some(note)
}

fn new_errors(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<String> {
    syntax::new_errors(path, before, after)
        .or_else(|| imports::new_errors(&context.root, path, before, after))
        .or_else(|| imports::new_unimported(&context.root, path, before, after))
        .or_else(|| imports::new_undefined(&context.root, path, before, after))
        .or_else(|| imports::new_undeclared(&context.root, path, before, after))
        .or_else(|| syntax::slips::new_slips(path, before, after))
}

/// The mistake that the model has left in a file, for a change that could not be made.
pub fn open(context: &ToolContext, path: &Path, content: &[u8]) -> Option<String> {
    let is_broken = context.broken.lock().unwrap().contains(path);
    let errors = is_broken.then(|| errors(context, path, content))??;
    let (_, what) = errors.split_once(":]\n")?;
    Some(format!(
        "[This edit changed nothing. The file still has a mistake from before:]\n{what}"
    ))
}

/// Looks at the content of a file for one kind of mistake.
type Step<'a> = dyn Fn(&[u8]) -> Option<Correction> + 'a;
type FindImports = fn(&Path, &Path, &[u8], &dyn Fn(&Path) -> bool) -> Option<Correction>;

/// Corrects what is surely a mistake: line breaks in quotes, brackets that are missing at the end, signs that were lost in a copy, code for
/// another kind of project, and imports that lead nowhere or are missing.
pub fn correct(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<Correction> {
    let mut all: Option<Correction> = None;
    let steps: [&Step; 9] = [
        &|content| line_breaks::correct(path, fine_before(context, path, before), content),
        &|content| last_brackets::correct(path, fine_before(context, path, before), content),
        &|content| correct_signs(context, path, before, content),
        &|content| imports::node::correct(&context.root, path, content),
        &|content| correct_imports(context, path, content, imports::without_itself),
        &|content| correct_imports(context, path, content, imports::correct_paths),
        &|content| correct_imports(context, path, content, imports::correct),
        &|content| correct_imports(context, path, content, imports::add_missing),
        &|content| imports::endings::correct(&context.root, path, content),
    ];
    for step in steps {
        let content = all.as_ref().map_or(after, |done| &done.content);
        if let Some(mut next) = step(content) {
            next.note
                .insert_str(0, all.as_ref().map_or("", |done| &done.note));
            all = Some(next);
        }
    }
    all
}

/// A file that is broken already is no example, and does not excuse a mistake.
fn fine_before<'a>(
    context: &ToolContext,
    path: &Path,
    before: Option<&'a [u8]>,
) -> Option<&'a [u8]> {
    before.filter(|_| !context.broken.lock().unwrap().contains(path))
}

fn correct_signs(
    context: &ToolContext,
    path: &Path,
    before: Option<&[u8]>,
    after: &[u8],
) -> Option<Correction> {
    let before = fine_before(context, path, before);
    let seen = context.seen.lock().unwrap();
    let others = seen
        .iter()
        .filter(|(other, _)| *other != path && syntax::is_same_language(other, path));
    let sources = others.map(|(_, content)| content.as_slice()).chain(before);
    let sources: Vec<&str> = sources
        .filter_map(|content| std::str::from_utf8(content).ok())
        .collect();
    lost_signs::correct(path, before, after, &sources)
}

/// Corrects imports that lead nowhere, or adds those that are missing. The first time only if the model made the file itself that has the name,
/// because otherwise it may be about to write what is missing. After that it had its chance.
fn correct_imports(
    context: &ToolContext,
    path: &Path,
    after: &[u8],
    find: FindImports,
) -> Option<Correction> {
    let was_told = context.broken.lock().unwrap().contains(path);
    let made = context.made.lock().unwrap();
    let is_sure = |file: &Path| was_told || made.contains(file);
    find(&context.root, path, after, &is_sure)
}

/// All files that the model has left with a mistake, and what is wrong in them now. One that was corrected in
/// another way, such as by a command or in the file that it imports, is not among them.
pub fn all_open(context: &ToolContext) -> Option<String> {
    let mut paths: Vec<_> = context.broken.lock().unwrap().iter().cloned().collect();
    paths.sort();
    let open = paths.iter().filter_map(|path| {
        let content = std::fs::read(path).ok()?;
        let errors = errors(context, path, &content)?;
        Some(format!(
            "{}:\n{errors}",
            paths::display(&context.root, path)
        ))
    });
    let open: Vec<String> = open.collect();
    (!open.is_empty()).then(|| open.join("\n"))
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn an_import_that_is_wrong_again_is_corrected() {
        let right = "export { mean } from './mean.js';\nexport { median } from './median.js';\n";
        let wrong = "export { mean, median } from './mean.js';\n";
        let old = "export { mean } from './mean.js';\n";
        let write = json!({"path": "index.js", "content": wrong});
        let edit = json!({"path": "index.js", "old_text": old.trim(), "new_text": wrong.trim()});
        for again in [Err(write), Ok(edit)] {
            let project = Project::new(&[
                ("mean.js", "export const mean = 1;\n"),
                ("median.js", "export const median = 1;\n"),
                ("index.js", old),
            ]);
            project.call(&ReadFile, json!({"path": "index.js"})).await;
            let first = json!({"path": "index.js", "content": wrong});
            let first = project.call(&WriteFile, first).await.text;
            assert!(first.contains("does not export median"), "{first}");
            assert_eq!(project.text("index.js"), wrong);
            let again = match again {
                Ok(edit) => project.call(&EditFile, edit).await,
                Err(write) => project.call(&WriteFile, write).await,
            };
            assert_eq!(project.text("index.js"), right, "{}", again.text);
            assert!(again.text.contains("was corrected"), "{}", again.text);
            assert!(!again.text.contains("does not export"), "{}", again.text);
        }

        // Here it is clear at once, because the model just made the file.
        let project = Project::new(&[("mean.js", "export const mean = 1;\n")]);
        for (path, content) in [
            ("median.js", "export const median = 1;\n"),
            ("index.js", wrong),
        ] {
            let input = json!({"path": path, "content": content});
            project.call(&WriteFile, input).await;
        }
        assert_eq!(project.text("index.js"), right);
    }

    use serde_json::json;

    use crate::{
        edit::{EditFile, WriteFile},
        read::ReadFile,
        testing::Project,
    };

    #[tokio::test]
    async fn a_mistake_is_named_until_it_is_gone() {
        let project = Project::new(&[("old.js", "let = ;;)\n")]);
        let write = async |path: &str, content: &str| {
            let input = json!({"path": path, "content": content});
            project.call(&WriteFile, input).await.text
        };
        assert!(write("a.js", "f(1;\n").await.contains("syntax error"));
        let again = write("a.js", "f(2;\n").await;
        assert!(
            again.contains("syntax error") && again.contains("wrong before too"),
            "{again}"
        );
        assert!(!write("a.js", "f(2);\n").await.contains("syntax error"));
        let new = write("a.js", "f(3;\n").await;
        assert!(
            new.contains("syntax error") && !new.contains("wrong before too"),
            "{new}"
        );

        // The same again changes nothing, and an edit that fails does not hide it.
        let same = write("a.js", "f(3;\n").await;
        assert!(
            same.contains("nothing changed") && same.contains("syntax error"),
            "{same}"
        );
        let input = json!({"path": "a.js", "old_text": "f(2);", "new_text": "f(3;"});
        let failed = project.call(&EditFile, input).await;
        assert!(
            failed.is_error && failed.text.contains("still has a mistake"),
            "{}",
            failed.text
        );

        // At the end only what is still wrong counts, however it was corrected.
        let open = project.context.mistakes().unwrap();
        assert!(
            open.starts_with("a.js:\n") && open.contains("syntax error"),
            "{open}"
        );
        std::fs::write(project.context.root.join("a.js"), "f(3);\n").unwrap();
        assert_eq!(project.context.mistakes(), None);

        // Somebody else wrote this one.
        project.call(&ReadFile, json!({"path": "old.js"})).await;
        assert!(!write("old.js", "let = ;)\n").await.contains("syntax error"));
    }

    #[tokio::test]
    async fn a_name_that_the_file_had_is_not_taken_from_there() {
        let project = Project::new(&[]);
        let write = async |content: &str| {
            let input = json!({"path": "price.js", "content": content});
            project.call(&WriteFile, input).await.text
        };
        write("export function price(net) {\n  return net;\n}\n").await;
        let less = "export function less(net) {\n  return price(net) / 2;\n}\n";
        let written = write(less).await;
        assert!(!written.contains("./price.js"), "{written}");
        assert_eq!(project.text("price.js"), less);
    }

    #[tokio::test]
    async fn a_copy_gets_its_lost_signs_back() {
        let shop = "class Cart {\n  get total() {\n    return 1;\n  }\n}\n";
        let project = Project::new(&[("shop.js", shop)]);
        let broken = json!({"path": "cart.js", "content": shop.replace("()", "")});
        // Without a look at the original, the model may mean something else.
        let written = project.call(&WriteFile, broken.clone()).await.text;
        assert!(written.contains("syntax error"), "{written}");
        project.call(&ReadFile, json!({"path": "shop.js"})).await;
        let line = json!({"path": "cart.js", "old_text": "get total {", "new_text": "get total {"});
        let edited = project.call(&EditFile, line).await.text;
        assert!(edited.contains("line 2: get total() {"), "{edited}");
        assert!(!edited.contains("syntax error"), "{edited}");
        assert_eq!(project.text("cart.js"), shop);
    }

    #[tokio::test]
    async fn an_edit_that_fails_does_not_say_that_it_was_made() {
        let project = Project::new(&[]);
        let broken = json!({"path": "a.js", "content": "f(;\n"});
        project.call(&WriteFile, broken).await;
        let edit = json!({"path": "a.js", "old_text": "g(", "new_text": "h("});
        let failed = project.call(&EditFile, edit).await.text;
        assert!(failed.contains("This edit changed nothing."), "{failed}");
        assert!(!failed.contains("The change was made"), "{failed}");
    }
}

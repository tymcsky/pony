//! Finds what a file still uses although a change took it out. Small models write a file again without a line that
//! the rest of it needs, or move a function and leave behind what it uses.

use std::{collections::BTreeMap, path::Path};

use crate::{ToolContext, imports};

/// Names that files had at their top level, each with the line that started them.
pub type Former = BTreeMap<String, String>;

/// Keeps what a file defined before a change.
pub fn remember(context: &ToolContext, path: &Path, before: Option<&[u8]>) {
    let defined = before.map_or(Vec::new(), |before| imports::defined_in(path, before));
    if !defined.is_empty() {
        let mut former = context.former.lock().unwrap();
        former.entry(path.into()).or_default().extend(defined);
    }
}

/// The names that a file with this content uses, although it neither has them any more nor imports them.
pub fn still_used(context: &ToolContext, path: &Path, content: &[u8]) -> Vec<(String, String)> {
    let former = context.former.lock().unwrap();
    let Some(former) = former.get(path) else {
        return Vec::new();
    };
    let unknown = imports::unknown(path, content);
    let lost = former.iter().filter(|(name, _)| unknown.contains(*name));
    lost.map(|(name, line)| (name.clone(), line.clone()))
        .collect()
}

/// `None` without names.
pub fn note(names: Vec<(String, String)>) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let lines = names.iter().map(|(name, line)| {
        format!(
            "{name} is still used in this file. It was defined here before by this line: {line}\n"
        )
    });
    let lines: String = lines.collect();
    Some(format!(
        "[The change was made, but the file still uses what is not in it any more, so the program would stop \
         there. Put it back next, or import it if it is in another file now:]\n{lines}"
    ))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{
        edit::{EditFile, WriteFile, mistakes},
        read::ReadFile,
        testing::Project,
    };

    const SHOP: &str = "const TAX = 0.2;\nlet sold = 0;\n\nexport function price(net) {\n  sold++;\n  \
                        return round(net * (1 + TAX));\n}\n\nfunction round(value) {\n  return \
                        Math.round(value * 100) / 100;\n}\n";

    async fn write(project: &Project, path: &str, content: &str) -> String {
        let input = json!({"path": path, "content": content});
        project.call(&WriteFile, input).await.text
    }

    #[tokio::test]
    async fn what_a_file_still_needs_is_named_until_it_is_back() {
        let project = Project::new(&[("shop.js", SHOP)]);
        project.call(&ReadFile, json!({"path": "shop.js"})).await;
        let head = "const TAX = 0.2;\nlet sold = 0;\n\n";
        let edit = json!({"path": "shop.js", "old_text": head, "new_text": ""});
        let result = project.call(&EditFile, edit).await.text;
        for line in [
            "TAX is still used in this file. It was defined here before by this line: const TAX = 0.2;",
            "sold is still used in this file. It was defined here before by this line: let sold = 0;",
        ] {
            assert!(result.contains(line), "{result}");
        }
        assert!(!result.contains("round is still used"), "{result}");
        assert!(mistakes::all_open(&project.context).is_some());

        let half = SHOP.replace("let sold = 0;\n", "");
        let result = write(&project, "shop.js", &half).await;
        assert!(result.contains("sold is still used"), "{result}");
        assert!(!result.contains("TAX is still used"), "{result}");
        let result = write(&project, "shop.js", SHOP).await;
        assert!(!result.contains("still used"), "{result}");
        assert!(mistakes::all_open(&project.context).is_none());
    }

    #[tokio::test]
    async fn what_moved_to_a_new_file_is_imported() {
        let project = Project::new(&[("shop.js", SHOP)]);
        project.call(&ReadFile, json!({"path": "shop.js"})).await;
        let round = "function round(value) {\n  return Math.round(value * 100) / 100;\n}\n";
        write(&project, "round.js", &format!("export {round}")).await;
        let edit = json!({"path": "shop.js", "old_text": round, "new_text": ""});
        let result = project.call(&EditFile, edit).await.text;
        assert!(result.contains("so Pony added it"), "{result}");
        assert!(!result.contains("still used"), "{result}");
        let shop = project.text("shop.js");
        let import = "import { round } from \"./round.js\";\n";
        assert!(shop.starts_with(import), "{shop}");
    }

    #[tokio::test]
    async fn python_gets_its_missing_import_too() {
        let project = Project::new(&[]);
        write(
            &project,
            "money.py",
            "def tax(net):\n    return net * 0.2\n",
        )
        .await;
        write(
            &project,
            "shop.py",
            "def price(net):\n    return net + tax(net)\n",
        )
        .await;
        let shop = project.text("shop.py");
        assert!(shop.starts_with("from money import tax\n"), "{shop}");

        // The other file takes something from this one, so an import back could stop both.
        write(
            &project,
            "a.py",
            "from b import two\n\ndef one():\n    return two()\n",
        )
        .await;
        let result = write(&project, "b.py", "def two():\n    return one()\n").await;
        assert!(!project.text("b.py").contains("import"), "{result}");
        assert!(result.contains("one is used, but neither"), "{result}");
    }
}

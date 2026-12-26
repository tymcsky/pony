//! Edits with an empty `old_text` in a file that has content. Small models mean the whole file with that,
//! and try the same edit again and again if the answer does not say what to do instead.

/// What an edit without `old_text` most likely means.
#[derive(Debug, PartialEq)]
pub enum Meaning {
    /// The new text is the new content of the file.
    WholeFile,
    /// For the model: why nothing was changed, and what to do.
    Unclear(String),
}

pub fn meaning(text: &str, new_text: &str, name: &str) -> Meaning {
    if new_text.trim() == text.trim() {
        return Meaning::Unclear(format!(
            "Nothing was changed: {name} already has exactly this content. If something is still missing \
             there, write it differently. Otherwise go on with the next step."
        ));
    }
    if repeats(text, new_text) {
        return Meaning::WholeFile;
    }
    Meaning::Unclear(format!(
        "Nothing was changed: old_text is empty, so it is not clear where new_text belongs in {name}. To \
         add lines, set old_text to the line before them, and new_text to that line and the new ones. To \
         replace the whole file, call write_file with path and content."
    ))
}

/// Whether the new text has at least half of the lines of the file. Adding it would put them there twice.
fn repeats(text: &str, new_text: &str) -> bool {
    let new: Vec<&str> = new_text.lines().map(str::trim).collect();
    let says_something = |line: &&str| line.chars().any(char::is_alphanumeric);
    let old: Vec<&str> = text.lines().map(str::trim).filter(says_something).collect();
    let kept = old.iter().filter(|line| new.contains(line)).count();
    kept > 0 && kept * 2 >= old.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{edit::EditFile, read::ReadFile, testing::Project};
    use serde_json::json;

    const SHOP: &str =
        "const TAX = 0.2;\n\nexport function price(net) {\n  return net * (1 + TAX);\n}\n";

    #[tokio::test]
    async fn a_file_that_is_written_out_again_is_replaced() {
        let project = Project::new(&[("shop.js", SHOP)]);
        project.call(&ReadFile, json!({"path": "shop.js"})).await;
        let new = SHOP.replace("0.2", "0.3");
        let input = json!({"path": "shop.js", "old_text": "", "new_text": new});
        let output = project.call(&EditFile, input).await;
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(project.text("shop.js"), new);
    }

    #[tokio::test]
    async fn a_file_that_was_not_read_is_not_replaced() {
        let project = Project::new(&[("shop.js", SHOP)]);
        let new = SHOP.replace("0.2", "0.3");
        let input = json!({"path": "shop.js", "old_text": "", "new_text": new});
        assert!(project.call(&EditFile, input).await.is_error);
        assert_eq!(project.text("shop.js"), SHOP);
    }

    #[tokio::test]
    async fn a_mistake_that_is_still_there_is_named_again() {
        let project = Project::new(&[]);
        let input = json!({"path": "a.js", "old_text": "", "new_text": "f(1;\n"});
        for _ in 0..2 {
            let output = project.call(&EditFile, input.clone()).await;
            assert!(output.text.contains("line 1: "), "{}", output.text);
        }
    }

    #[test]
    fn a_new_part_is_not_the_whole_file() {
        let new = "export function round(value) {\n  return Math.round(value);\n}\n";
        let Meaning::Unclear(why) = meaning(SHOP, new, "shop.js") else {
            panic!("this would lose the rest of the file");
        };
        assert!(why.contains("To add lines"), "{why}");
    }

    #[test]
    fn the_same_content_is_named_as_such() {
        let Meaning::Unclear(why) = meaning(SHOP, SHOP.trim(), "shop.js") else {
            panic!("there is nothing to change");
        };
        assert!(why.contains("already has exactly this"), "{why}");
    }
}

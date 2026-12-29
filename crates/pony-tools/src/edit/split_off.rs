//! Edits of a file that does not exist, with code from another one. A small model that has to split a file
//! means the new part with that, and wants it to be written.

use crate::ToolContext;

/// With fewer lines, they could be the same by accident.
const MIN_LINES: usize = 3;
/// Shorter lines, such as `}`, are in every file.
const MIN_LINE: usize = 4;

/// Whether most of this text is in one of the files that the model has seen.
pub fn is_part_of_another(context: &ToolContext, text: &str) -> bool {
    let lines: Vec<&str> = said(text).collect();
    let seen = context.seen.lock().unwrap();
    let mut files = seen
        .values()
        .filter_map(|content| std::str::from_utf8(content).ok());
    lines.len() >= MIN_LINES
        && files.any(|content| {
            let theirs: Vec<&str> = said(content).collect();
            let same = lines.iter().filter(|line| theirs.contains(line)).count();
            same * 3 >= lines.len() * 2
        })
}

/// The lines that say something. What a move exports was often not exported before.
fn said(text: &str) -> impl Iterator<Item = &str> {
    text.lines()
        .map(|line| line.trim().trim_start_matches("export "))
        .filter(|line| line.len() >= MIN_LINE)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{edit::EditFile, read::ReadFile, testing::Project};

    const SHOP: &str = "const TAX = 0.2;\n\nexport function price(net) {\n  const all = net * TAX;\n  \
                        return net + all;\n}\n\nexport class Cart {}\n";

    #[tokio::test]
    async fn a_part_of_a_known_file_goes_into_the_new_one() {
        let project = Project::new(&[("shop.js", SHOP)]);
        let part = SHOP.replace("\nexport class Cart {}\n", "");
        let part = part.replace("const TAX = 0.2", "export const TAX = 0.25");
        let edit = |path: &str, new: &str| json!({"path": path, "old_text": SHOP, "new_text": new});
        // The model does not know that file yet.
        let output = project.call(&EditFile, edit("price.js", &part)).await;
        assert!(output.is_error, "{}", output.text);
        project.call(&ReadFile, json!({"path": "shop.js"})).await;
        let output = project.call(&EditFile, edit("price.js", &part)).await;
        assert!(!output.is_error, "{}", output.text);
        assert_eq!(project.text("price.js"), part);

        let other = "function a() {\n  let first = 1;\n  let next = 2;\n  return next;\n}\n";
        let output = project.call(&EditFile, edit("cart.js", other)).await;
        assert!(output.text.contains("does not exist"), "{}", output.text);
        // The path is wrong, and the file is somewhere else.
        let output = project.call(&EditFile, edit("src/shop.js", &part)).await;
        assert!(output.text.contains("Did you mean"), "{}", output.text);
    }
}

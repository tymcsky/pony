//! Notices when the model writes a new file with a copy of code that the project has already. It then mostly
//! wants to move the code, and would go on to take it out of the old file by hand.

use std::path::Path;

use serde_json::json;

use crate::{ToolContext, imports, paths};

pub async fn note(context: &ToolContext, path: &Path, content: &[u8]) -> Option<String> {
    let (root, path) = (context.root.clone(), path.to_owned());
    let code = std::str::from_utf8(content).ok()?.replace("\r\n", "\n");
    if !path.starts_with(&root) {
        return None;
    }
    let to = paths::display(&root, &path);
    let copies = tokio::task::spawn_blocking(move || imports::copies(&root, &path, &code)).await;
    let (from, names) = copies.expect("looking for copies does not panic")?;
    let from = paths::display(&context.root, &from);
    let input = json!({"names": names, "from": from, "to": to});
    Some(format!(
        "\n[{} is in {from} too, so it is there twice now. If you are moving it, call move_code with {input} next. \
         That takes it out of {from}, adds what it needs, and corrects all imports.]\n",
        names.join(", ")
    ))
}

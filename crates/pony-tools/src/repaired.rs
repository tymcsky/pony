//! Repairs commands with small slips in the code that they pass to Node or Python. The model otherwise looks for
//! the mistake in the project, where there is none.

use std::path::PathBuf;

use crate::{ToolContext, imports, requote};

const NOTE_ON_ENDINGS: &str = "\n[An import in Node needs the ending of the file, so Pony added it to this \
                               command.]";

/// The command as it should be, and what to tell the model about that.
pub fn repaired(context: &ToolContext, command: String) -> (String, String) {
    let mut note = String::new();
    let mut command = command;
    if let Some(new) = requote::requoted(&command, &context.shell) {
        command = new;
        note.push_str(requote::NOTE);
    }
    if let Some(new) = with_endings(context, &command) {
        command = new;
        note.push_str(NOTE_ON_ENDINGS);
    }
    (command, note)
}

fn with_endings(context: &ToolContext, command: &str) -> Option<String> {
    let start = requote::start_of_script(command)?;
    let (before, code) = command.split_at(start);
    if !code.contains("import") {
        return None;
    }
    let folder = folder(context, before)?;
    let code = imports::endings::in_code(&context.root, &folder, code)?;
    Some(format!("{before}{code}"))
}

/// Where the command runs. `None` if what comes first is more than a change of the folder.
fn folder(context: &ToolContext, before: &str) -> Option<PathBuf> {
    let Some((first, _)) = before.split_once("&&") else {
        return Some(context.root.clone());
    };
    let folder = first.trim().strip_prefix("cd ")?;
    context
        .resolve(folder.trim().trim_matches(['"', '\'']))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[test]
    fn an_import_without_its_ending_is_found_from_the_folder_of_the_command() {
        let project = Project::new(&[("src/cart.js", "export const sum = 1;\n")]);
        let repaired = |command: &str| repaired(&project.context, command.into());
        let command = |start: &str, source: &str| {
            format!("{start}node -e \"import {{ sum }} from '{source}'; console.log(sum)\"")
        };
        let (new, note) = repaired(&command("", "./src/cart"));
        assert_eq!(new, command("", "./src/cart.js"));
        assert_eq!(note, NOTE_ON_ENDINGS);
        let (new, _) = repaired(&command("cd src && ", "./cart"));
        assert_eq!(new, command("cd src && ", "./cart.js"));
        for same in [
            command("", "./cart"),
            command("make && ", "./src/cart"),
            command("", "./src/cart.js"),
        ] {
            assert_eq!(repaired(&same), (same.clone(), String::new()));
        }
    }
}

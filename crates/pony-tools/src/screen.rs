//! Finds commands that want to use the screen, the mouse or the keyboard of the person. In the sandbox
//! of Windows they cannot, but some of them end as if they had.

use std::{fs, path::Path};

use crate::{ToolContext, paths, shell::TOOLS_VARIABLE};

/// How such a command calls Windows. Only a call counts, so that one can still search for the names.
const CALLS: [&str; 6] = [
    ".copyfromscreen(",
    "::mouse_event(",
    "::sendinput(",
    "::setcursorpos(",
    "::sendwait(",
    "pyautogui.",
];
/// A longer script is not one that only clicks.
const MAX_SCRIPT: u64 = 64 * 1024;

/// Why a command cannot work in the sandbox. `None` if nothing speaks against it.
pub fn problem(script: &str, context: &ToolContext) -> Option<String> {
    let call = call_in(script).or_else(|| {
        let mut files = script_files(script, context.tools.as_deref());
        files.find_map(|file| {
            let path = paths::resolve(&context.root, &file).ok()?;
            let is_short = fs::metadata(&path).is_ok_and(|meta| meta.len() <= MAX_SCRIPT);
            // A file that cannot be read is no reason against the command, which will say so itself.
            let text = is_short.then(|| fs::read(&path).ok()).flatten()?;
            call_in(&String::from_utf8_lossy(&text))
        })
    })?;
    Some(format!(
        "The command did not run, because it calls {call}. The sandbox gives commands a screen of \
         their own that shows nothing, so they cannot take pictures of the person's screen, click or \
         press keys there, even if they say that they did. Open the program with open_app and kind \
         \"window\", and use use_app for its clicks, keys and pictures. Its action zoom helps to find \
         the right point."
    ))
}

fn call_in(text: &str) -> Option<&'static str> {
    let text = text.to_lowercase();
    let found = CALLS.into_iter().find(|call| text.contains(call))?;
    Some(found.trim_matches([':', '.', '(']))
}

/// The scripts that a command names.
fn script_files(script: &str, tools: Option<&Path>) -> impl Iterator<Item = String> {
    let script = match tools {
        Some(tools) => {
            let tools = tools.to_string_lossy();
            script
                .replace(&format!("${{env:{TOOLS_VARIABLE}}}"), &tools)
                .replace(&format!("$env:{TOOLS_VARIABLE}"), &tools)
        }
        None => script.to_owned(),
    };
    // A path with spaces is in quotes, and one without them ends at a space.
    let quoted = script.split(['"', '\'']).skip(1).step_by(2);
    let bare = script.split(|c: char| c.is_whitespace() || "\"';&|()".contains(c));
    let files = quoted.chain(bare).filter(|word| {
        let word = word.to_lowercase();
        word.ends_with(".ps1") || word.ends_with(".py")
    });
    files.map(str::to_owned).collect::<Vec<_>>().into_iter()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[test]
    fn a_command_that_clicks_is_found_also_in_a_script() {
        let mut project = Project::new(&[
            (
                "my tools/click.ps1",
                "[W.Mouse]::mouse_event(2, 0, 0, 0, 0)",
            ),
            ("shot.py", "import pyautogui\npyautogui.click()"),
            ("build.ps1", "cargo build"),
        ]);
        project.context.tools = Some(project.context.root.join("my tools"));
        for script in [
            "$g.CopyFromScreen(0, 0, 0, 0, $size)",
            "[Windows.Forms.SendKeys]::SendWait('a')",
            r#"& "$env:PONY_TOOLS/click.ps1" -X 5"#,
            "powershell -File './my tools/click.ps1'",
            "python shot.py; echo done",
        ] {
            let problem = problem(script, &project.context);
            assert!(problem.is_some_and(|p| p.contains("use_app")), "{script}");
        }
        for script in [
            "./build.ps1",
            "rg CopyFromScreen src",
            "./missing.ps1",
            "godot --path .",
        ] {
            assert_eq!(problem(script, &project.context), None, "{script}");
        }
    }
}

//! Notices a command that tries its own copy of a function instead of the one in the project. A small model likes
//! to type its function again behind `node -e`, and takes the result for a proof that the file is right.

use std::path::{Path, PathBuf};

use crate::{
    ToolContext,
    imports::{is_python, is_script, only_file_with},
    paths,
};

/// Programs that run code from their arguments or their input.
const INTERPRETERS: [&str; 5] = ["bun", "deno", "node", "python", "python3"];
/// What stands before such code.
const CODE_FOLLOWS: [&str; 6] = ["-e", "-c", "-p", "--eval", "--print", "-pe"];

/// Longer files are no quick tries.
const MAX_BYTES: u64 = 100_000;

/// What to say about a command that tries a copy of a function of the project, in the command itself or in a file
/// that the model wrote for the try.
pub fn hint(context: &ToolContext, command: &str) -> Option<String> {
    if has_code(command) {
        return hint_for_code(&context.root, command);
    }
    let script = script_of(command)?;
    let path = context.resolve(script).ok()?;
    let is_small = path.metadata().is_ok_and(|file| file.len() <= MAX_BYTES);
    // A file of the project can have a function of its own with the same name.
    if !is_small || path.starts_with(&context.root) {
        return None;
    }
    let code = std::fs::read_to_string(&path).ok()?;
    let (name, file) = copy_in(&context.root, &code)?;
    let shown = paths::display(&context.root, &file);
    let import = match is_python(&file) {
        true => format!(
            "Add the folder of {} to sys.path there, and import it",
            file.display()
        ),
        false => {
            let path = file.display().to_string().replace('\\', "/");
            // With only its letter, a drive would look like the start of an address.
            let start = if cfg!(windows) { "file:///" } else { "" };
            format!("Import it there: import {{ {name} }} from '{start}{path}'")
        }
    };
    Some(format!(
        "\n[{script} has its own {name}, so its result says nothing about the one in {shown}. {import}]"
    ))
}

/// The file that a command runs with one of the interpreters.
fn script_of(command: &str) -> Option<&str> {
    let mut parts = command.split_whitespace();
    parts.find(|word| INTERPRETERS.contains(word))?;
    let script = parts.find(|word| !word.starts_with('-'))?;
    let script = script.trim_matches(['\'', '"', ';']);
    let endings = [".js", ".mjs", ".cjs", ".ts", ".mts", ".py"];
    endings
        .iter()
        .any(|ending| script.ends_with(ending))
        .then_some(script)
}

/// A function that this code defines although the project has it, and the file there. `None` if the code names that
/// file, because it could load it, or write it.
fn copy_in<'a>(root: &Path, code: &'a str) -> Option<(&'a str, PathBuf)> {
    made_in(code).into_iter().find_map(|name| {
        let file = only_file_with(root, name)?;
        let stem = file.file_stem()?.to_str()?;
        let is_named = words(code).any(|word| word == stem);
        (!is_named).then(|| (name, file.clone()))
    })
}

fn hint_for_code(root: &Path, command: &str) -> Option<String> {
    let (name, file) = copy_in(root, command)?;
    let shown = paths::display(root, &file).replace('\\', "/");
    let example = how_to_call(name, &file, &shown);
    Some(format!(
        "\n[This command made its own {name}, so its result says nothing about the one in {shown}.{example}]"
    ))
}

fn has_code(command: &str) -> bool {
    let mut parts = command.split_whitespace();
    let runs = parts.any(|word| INTERPRETERS.contains(&word));
    runs && parts.any(|word| CODE_FOLLOWS.contains(&word) || word.starts_with("<<"))
}

/// The functions that the code in a command defines.
fn made_in(command: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut before = "";
    for word in words(command) {
        let is_made = match before {
            "function" | "def" => true,
            "const" | "let" | "var" => is_function(after(command, word)),
            _ => false,
        };
        if is_made {
            names.push(word);
        }
        before = word;
    }
    names
}

/// The text behind a part of it.
fn after<'a>(text: &'a str, part: &str) -> &'a str {
    &text[part.as_ptr() as usize - text.as_ptr() as usize + part.len()..]
}

/// Whether ` = (a, b) => ...` or ` = function ...` follows.
fn is_function(rest: &str) -> bool {
    let Some(value) = rest.trim_start().strip_prefix('=') else {
        return false;
    };
    let value = value.trim_start();
    let value = value.strip_prefix("async").unwrap_or(value).trim_start();
    let Some((values, _)) = value.split_once("=>") else {
        return value.starts_with("function");
    };
    let is_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    value.starts_with("function")
        || values.trim_end().chars().all(is_name)
        || values.starts_with('(')
            && values.trim_end().find(')') == Some(values.trim_end().len() - 1)
}

fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '$')))
        .filter(|word| !word.is_empty())
}

/// A command that calls the function of the project, if it is sure to find it.
fn how_to_call(name: &str, file: &Path, shown: &str) -> String {
    let command = if is_python(file) {
        let module = shown.trim_end_matches(".py").replace('/', ".");
        let is_plain = module.split('.').all(|part| words(part).eq([part]));
        (is_plain && !shown.starts_with("src/"))
            .then(|| format!("python3 -c \"from {module} import {name}; print({name}(...))\""))
    } else {
        let is_plain = is_script(file)
            && [".js", ".mjs", ".cjs"]
                .iter()
                .any(|end| shown.ends_with(end));
        is_plain.then(|| {
            format!(
                "node --input-type=module -e \"import {{ {name} }} from './{shown}'; console.log({name}(...))\""
            )
        })
    };
    command.map_or_else(
        || " Import that one to try it.".into(),
        |command| format!(" To try that one, run this with your values:\n{command}"),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    #[test]
    fn a_copy_in_a_command_is_no_test_of_the_file() {
        let project = Project::new(&[
            (
                "lib/cart.js",
                "export function price(a, b) { return a; }\nexport const LIMIT = 3;\n",
            ),
            ("tools.py", "def total(a):\n    return a\n"),
        ]);
        let hint = |command: &str| hint(&project.context, command);
        for command in [
            "node -e \"const price = (v, l) => v.toFixed(2); console.log(price(1, 'de'))\"",
            "cd /tmp/x && node -e 'const price = async v => v; price(1)'",
            "node --input-type=module -e 'function price(a) { return a }'",
            "node <<'EOF'\nvar price = function (a) { return a };\nEOF",
        ] {
            let hint = hint(command).unwrap();
            assert!(hint.contains("made its own price"), "{hint}");
            assert!(
                hint.contains("import { price } from './lib/cart.js'"),
                "{hint}"
            );
        }
        let python = hint("python3 -c 'def total(a): return a\nprint(total(1))'").unwrap();
        assert!(
            python.contains("from tools import total; print(total(...))"),
            "{python}"
        );
        for command in [
            "node -e \"import('./lib/cart.js').then(({ price }) => { const x = () => price(1) })\"",
            "node -e \"const price = 3; console.log(price)\"",
            "node -e \"const price = list.map((a) => a + 1)\"",
            "node -e \"const LIMIT = 3\"",
            "node -e \"const other = (a) => a\"",
            "cat > lib/cart.js <<'EOF'\nfunction price() {}\nEOF\nnode -e 'function price() {}'",
            "echo 'function price() {}'",
        ] {
            assert_eq!(hint(command), None, "{command}");
        }
    }

    #[test]
    fn a_copy_in_a_file_for_the_try_is_no_test_either() {
        let project = Project::new(&[("cart.js", "export function price(a) { return a; }\n")]);
        let outside = tempfile::tempdir().unwrap();
        let file = outside.path().join("try.mjs");
        let command = format!("node --test-only {}", file.display());
        for (code, is_copy) in [
            (
                "function price(a) { return a; }\nconsole.log(price(1));\n",
                true,
            ),
            (
                "import { price } from '/x/cart.js';\nconst total = (a) => price(a);\n",
                false,
            ),
        ] {
            std::fs::write(&file, code).unwrap();
            let hint = hint(&project.context, &command);
            assert_eq!(hint.is_some(), is_copy, "{hint:?}");
            if let Some(hint) = hint {
                assert!(hint.contains("import { price } from '"), "{hint}");
            }
        }
    }
}

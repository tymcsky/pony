//! Notices a command that tries its own copy of a function instead of the one in the project. A small model likes
//! to type its function again behind `node -e`, and takes the result for a proof that the file is right.

use std::path::Path;

use crate::{
    imports::{is_python, is_script, only_file_with},
    paths,
};

/// Programs that run code from their arguments or their input.
const INTERPRETERS: [&str; 5] = ["bun", "deno", "node", "python", "python3"];
/// What stands before such code.
const CODE_FOLLOWS: [&str; 6] = ["-e", "-c", "-p", "--eval", "--print", "-pe"];

/// What to say about a command that made a function of the project itself, and does not use the file.
pub fn hint(root: &Path, command: &str) -> Option<String> {
    if !has_code(command) {
        return None;
    }
    let (name, file) = made_in(command).into_iter().find_map(|name| {
        let file = only_file_with(root, name)?;
        let stem = file.file_stem()?.to_str()?;
        // The command could load the file, or write it.
        (!words(command).any(|word| word == stem)).then(|| (name, file.clone()))
    })?;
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
        let hint = |command: &str| hint(&project.context.root, command);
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
}

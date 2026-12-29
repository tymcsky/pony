//! Repairs a command such as `node -e 'require('./cart')'`. Its code has the same quotes inside that are around it,
//! so the shell takes them away, and the program gets something else. Small models then look for the mistake in the
//! code, which is right.

use std::path::Path;

use crate::{Shell, ShellKind, imports::is_script, syntax::count_errors};

pub const NOTE: &str = "\n[The code in this command had the same quotes inside that are around it, and the shell \
                        would have ended it there. Pony escaped them.]";

/// The command with its inner quotes escaped. `None` if it has none, or if it is not sure what is meant.
pub fn requoted(command: &str, shell: &Shell) -> Option<String> {
    // Windows PowerShell breaks quotes in the arguments of programs in any case.
    if shell.is_old_powershell() {
        return None;
    }
    let (start, quote, file) = code_start(command)?;
    let end = command.rfind(quote).filter(|end| *end > start)?;
    let code = &command[start..end];
    let is_clear = match quote {
        '"' => !code.contains(['$', '`', '\\']),
        _ if shell.kind == ShellKind::PowerShell => !code.contains("''"),
        _ => !code.contains("'\\''") && !code.contains("'\"'\"'"),
    };
    // Every second piece is what the shell sees outside of the quotes.
    let mut outside = code.split(quote).skip(1).step_by(2).peekable();
    if !is_clear
        || outside.peek().is_none()
        || outside.any(|part| part.contains([';', '&', '|', '<', '>', '\n']))
    {
        return None;
    }
    if count_errors(Path::new(file), code) != Some(0) {
        return None;
    }
    let escaped = match shell.kind {
        ShellKind::Posix => code.replace('\'', "'\\''"),
        ShellKind::PowerShell => code.replace('\'', "''"),
    };
    let (before, after) = (&command[..start - 1], &command[end + 1..]);
    Some(format!("{before}'{escaped}'{after}"))
}

/// Where the code for Node begins in a command that has some.
pub fn start_of_script(command: &str) -> Option<usize> {
    let (start, _, file) = code_start(command)?;
    is_script(Path::new(file)).then_some(start)
}

/// Where the code of a command begins, the quote in front of it, and the name of a file in its language.
fn code_start(command: &str) -> Option<(usize, char, &'static str)> {
    let mut words = command.split_whitespace();
    let program = words.find(|word| ["node", "bun", "python", "python3"].contains(word))?;
    let (file, options) = match program {
        "node" | "bun" => ("code.mjs", &["-e", "-p", "-pe", "--eval", "--print"][..]),
        _ => ("code.py", &["-c"][..]),
    };
    let option = words.find(|word| options.contains(word) || !word.starts_with('-'))?;
    if !options.contains(&option) {
        return None;
    }
    let after = option.as_ptr() as usize - command.as_ptr() as usize + option.len();
    let rest = &command[after..];
    let code = rest.trim_start();
    let quote = code.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    Some((after + rest.len() - code.len() + 1, quote, file))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash() -> Shell {
        Shell {
            kind: ShellKind::Posix,
            program: "bash".into(),
        }
    }

    #[test]
    fn quotes_inside_of_code_are_escaped() {
        for (command, fixed) in [
            (
                "node -e 'const { f } = require('./cart'); console.log(f(1, \"de\"))';",
                r#"node -e 'const { f } = require('\''./cart'\''); console.log(f(1, "de"))';"#,
            ),
            (
                "cd x && python3 -c \"print(\"hi, you\")\"",
                "cd x && python3 -c 'print(\"hi, you\")'",
            ),
            (
                "node -p ''a'.split('')'",
                r"node -p ''\''a'\''.split('\'''\'')'",
            ),
            (
                "node --input-type=module -e 'import a from 'a'' 2>&1",
                r"node --input-type=module -e 'import a from '\''a'\''' 2>&1",
            ),
        ] {
            assert_eq!(
                requoted(command, &bash()).as_deref(),
                Some(fixed),
                "{command}"
            );
        }
    }

    #[test]
    fn other_commands_stay_as_they_are() {
        for command in [
            "node -e 'console.log(1)'",
            "node -e 'console.log(\"a\")'",
            "node -e 'console.log(1)' 'one two'",
            "node -e 'a()' && node -e 'b()'",
            "node -e 'a()\n'; echo '\nb()'",
            r"node -e 'console.log('\''a'\'')'",
            "node -e \"console.log(\"$HOME\")\"",
            "node -e 'console.log('a)'",
            "node run.js 'print('a')'",
            "echo 'it's'",
        ] {
            assert_eq!(requoted(command, &bash()), None, "{command}");
        }
    }
}

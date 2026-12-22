//! Splitting a shell command into the programs it runs.
//!
//! This is not a shell parser. It understands only commands whose meaning is plain, and gives up on
//! everything else: variables, substitutions, globs, redirections to files, escapes. The permission
//! gate asks the user about each command that it cannot read.

use pony_tools::ShellKind;

/// The words of each program in the command, or `None` if the command is not plain.
pub fn split(script: &str, shell: ShellKind) -> Option<Vec<Vec<String>>> {
    let powershell = shell == ShellKind::PowerShell;
    // PowerShell also reads typographic quotes and dashes as syntax.
    if powershell && !script.is_ascii() {
        return None;
    }
    let mut commands = Vec::new();
    let mut words: Vec<String> = Vec::new();
    let mut word: Option<String> = None;
    let mut rest = script.trim();

    while let Some(c) = rest.chars().next() {
        if word.is_none()
            && let Some(after) = harmless_redirect(rest, powershell)
        {
            rest = after;
            continue;
        }
        let mut len = c.len_utf8();
        match c {
            ' ' | '\t' => words.extend(word.take()),
            '\n' | ';' | '|' | '&' => {
                words.extend(word.take());
                if rest.starts_with("&&") || rest.starts_with("||") {
                    len = 2;
                } else if c == '&' {
                    return None;
                }
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
            }
            '\'' | '"' => {
                let end = rest[1..].find(c)? + 1;
                let quoted = &rest[1..end];
                if c == '"' && quoted.contains(['$', '`', '\\', '!']) {
                    return None;
                }
                // Two quotes in a row are one literal quote in PowerShell.
                if powershell && rest[end + 1..].starts_with(c) {
                    return None;
                }
                word.get_or_insert_default().push_str(quoted);
                len = end + 1;
            }
            '\\' if powershell => word.get_or_insert_default().push(c),
            '~' | '#' if word.is_some() => word.get_or_insert_default().push(c),
            '\\' | '$' | '`' | '(' | ')' | '{' | '}' | '<' | '>' | '*' | '?' | '[' | ']' | '~'
            | '#' | '!' => return None,
            '@' if powershell => return None,
            c if c.is_control() => return None,
            c => word.get_or_insert_default().push(c),
        }
        rest = &rest[len..];
    }
    words.extend(word);
    if !words.is_empty() {
        commands.push(words);
    }
    // `A=1 program` sets a variable, and PowerShell passes everything after `--%` on unread.
    let odd = |words: &Vec<String>| words[0].contains('=') || words.iter().any(|w| w == "--%");
    (!commands.is_empty() && !commands.iter().any(odd)).then_some(commands)
}

/// Skips a redirection that writes no file.
fn harmless_redirect(rest: &str, powershell: bool) -> Option<&str> {
    let targets: &[&str] = match powershell {
        true => &["2>&1", "2>$null", ">$null"],
        false => &["2>&1", "2>/dev/null", ">/dev/null", "&>/dev/null"],
    };
    targets.iter().find_map(|target| {
        let after = rest.strip_prefix(target)?;
        let ends = after.is_empty() || after.starts_with([' ', '\t', '\n', ';', '|', '&']);
        ends.then_some(after)
    })
}

/// A rough split of any command, for finding what a deny rule names. It can miss a program that is
/// hidden on purpose.
pub fn rough_split(script: &str) -> Vec<Vec<String>> {
    script
        .split([';', '|', '&', '\n', '(', ')', '{', '}', '`', '$'])
        .map(|part| {
            part.split_whitespace()
                .map(|word| word.replace(['\'', '"', '\\'], ""))
                .filter(|word| !word.is_empty())
                .collect::<Vec<_>>()
        })
        .filter(|words| !words.is_empty())
        .collect()
}

/// The arguments of a command that only reads files and prints. `None` if it could do more. Each
/// argument that could name a file still has to be checked.
pub fn read_only_args(words: &[String]) -> Option<&[String]> {
    let (program, args) = words.split_first()?;
    match program.as_str() {
        "pwd" | "ls" | "dir" | "cat" | "head" | "tail" | "wc" | "echo" | "whoami"
        | "Get-Content" | "Get-ChildItem" | "Get-Location" | "Write-Output" => Some(args),
        "git" => {
            let (subcommand, args) = args.split_first()?;
            let reads = matches!(
                subcommand.as_str(),
                "status" | "log" | "diff" | "show" | "blame" | "ls-files" | "rev-parse"
            );
            // Git accepts shortened options, so refuse everything that starts like one that writes
            // a file or runs a program.
            let risky = |arg: &String| {
                arg != "--oneline"
                    && ["--o", "--ext", "--textc", "--no-i", "-O"]
                        .iter()
                        .any(|start| arg.starts_with(start))
            };
            (reads && !args.iter().any(risky)).then_some(args)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn posix(script: &str) -> Option<Vec<String>> {
        let commands = split(script, ShellKind::Posix)?;
        Some(commands.iter().map(|words| words.join(" ")).collect())
    }

    #[test]
    fn plain_commands_are_split() {
        assert_eq!(posix("cargo  test").unwrap(), ["cargo test"]);
        assert_eq!(
            posix("cd src && ls -l | head -n 5; echo 'a; b' 2>&1").unwrap(),
            ["cd src", "ls -l", "head -n 5", "echo a; b"]
        );
        assert_eq!(posix("cat x 2>/dev/null").unwrap(), ["cat x"]);
        assert_eq!(posix("git log HEAD~2").unwrap(), ["git log HEAD~2"]);
        assert_eq!(posix("r'm' -rf \"x y\"").unwrap(), ["rm -rf x y"]);
    }

    #[test]
    fn anything_else_is_refused() {
        for script in [
            "echo $(rm x)",
            "echo `rm x`",
            "echo \"$(rm x)\"",
            "cat x > y",
            "cat x >/dev/nullx",
            "sleep 1 &",
            "A=1 ls",
            "ls *.rs",
            "cat ~/x",
            "echo 'open",
            "r\\m x",
            "{ ls; }",
            "ls # x",
            "ls\rx",
            "",
        ] {
            assert_eq!(posix(script), None, "{script}");
        }
    }

    #[test]
    fn powershell_has_its_own_syntax() {
        let split = |script| split(script, ShellKind::PowerShell);
        assert_eq!(split(r"cat src\main.rs").unwrap()[0][1], r"src\main.rs");
        for script in [
            "ls @args",
            "echo 'a''b'",
            "git --% x",
            "echo \u{2018}a\u{2019}",
            "& x",
        ] {
            assert!(split(script).is_none(), "{script}");
        }
    }

    #[test]
    fn git_can_write_files_with_some_options() {
        let reads = |script: &str| {
            let words: Vec<_> = script.split(' ').map(String::from).collect();
            read_only_args(&words).is_some()
        };
        assert!(reads("git diff --stat HEAD"));
        assert!(reads("git log --oneline -5"));
        assert!(!reads("git diff --outp=x"));
        assert!(!reads("git diff --o=x"));
        assert!(!reads("git -c a=b status"));
        assert!(!reads("git push"));
        assert!(!reads("rm x"));
    }
}

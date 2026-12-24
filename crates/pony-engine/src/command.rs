//! Splitting a shell command into the programs it runs.
//!
//! This is not a shell parser. It understands only commands whose meaning is plain, and gives up on
//! everything else: variables, substitutions, globs, redirections to files, escapes. The permission
//! gate asks the user about each command that it cannot read.

use pony_tools::ShellKind;

/// The words of each program in the command, or `None` if the command is not plain.
pub fn split(script: &str, shell: ShellKind) -> Option<Vec<Vec<String>>> {
    split_with(script, shell, None)
}

/// The same for a Posix shell, with `~` and `$HOME` replaced by the user's folder. Rules must not see
/// this, because they are about the text that the person sees.
pub fn split_in_home(script: &str, user_folder: &str) -> Option<Vec<Vec<String>>> {
    // The shell would split other paths into words, or look for files that match them.
    let is_plain = |c: char| c.is_ascii_alphanumeric() || "/._-".contains(c);
    let is_usable = user_folder.starts_with('/') && user_folder.chars().all(is_plain);
    is_usable.then(|| split_with(script, ShellKind::Posix, Some(user_folder)))?
}

fn split_with(
    script: &str,
    shell: ShellKind,
    user_folder: Option<&str>,
) -> Option<Vec<Vec<String>>> {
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
        if word.is_none()
            && let Some(folder) = user_folder
            && let Some(after) = after_home(rest)
        {
            word = Some(folder.into());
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
                let mut quoted = &rest[1..end];
                if word.is_none()
                    && c == '"'
                    && let Some(folder) = user_folder
                    && let Some(after) = quoted.strip_prefix("$HOME")
                    && (after.is_empty() || after.starts_with('/'))
                {
                    word = Some(folder.into());
                    quoted = after;
                }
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

/// Skips `~` or `$HOME`, if that is a whole word or the first folder of a path.
fn after_home(rest: &str) -> Option<&str> {
    let after = rest.strip_prefix('~').or(rest.strip_prefix("$HOME"))?;
    let ends = after.is_empty() || after.starts_with(['/', ' ', '\t', '\n', ';', '|', '&']);
    ends.then_some(after)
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

/// The files that a command deletes, if it does nothing else and names each of them.
pub fn deleted_files(script: &str, shell: ShellKind) -> Option<Vec<String>> {
    let powershell = shell == ShellKind::PowerShell;
    // Without its quotes, a comma in a name looks like one between two names.
    if powershell && script.contains(',') && script.contains(['\'', '"']) {
        return None;
    }
    let mut files = Vec::new();
    for words in split(script, shell)? {
        let (program, args) = words.split_first()?;
        let program = program.to_lowercase();
        let deletes: &[&str] = match powershell {
            true => &["remove-item", "rm", "del", "ri", "erase"],
            false => &["rm"],
        };
        if !deletes.contains(&&*program) {
            return None;
        }
        let before = files.len();
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            match (powershell, &*arg.to_lowercase()) {
                (true, "-force" | "-path" | "-literalpath") | (false, "-f") => {}
                (true, "-erroraction" | "-ea") => {
                    args.next()?;
                }
                (_, option) if option.starts_with('-') => return None,
                (true, _) => {
                    let names = arg.split(',').filter(|name| !name.is_empty());
                    files.extend(names.map(str::to_owned));
                }
                (false, _) => files.push(arg.clone()),
            }
        }
        if files.len() == before {
            return None;
        }
    }
    Some(files)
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
    fn the_folder_of_the_user_is_known() {
        let split = |script| split_in_home(script, "/home/u");
        for script in [
            "cat ~/a",
            "cat $HOME/a",
            "cat \"$HOME/a\"",
            "cat \"$HOME\"/a",
        ] {
            assert_eq!(split(script).unwrap(), [["cat", "/home/u/a"]], "{script}");
        }
        assert_eq!(split("ls ~; pwd").unwrap()[0], ["ls", "/home/u"]);
        assert_eq!(split("cat '$HOME/a'").unwrap(), [["cat", "$HOME/a"]]);
        for script in [
            "cat ~other/a",
            "cat ~+/a",
            "cat $HOMES/a",
            "cat \"$HOMES/a\"",
            "cat ~\"/a\"",
            "cat ~/$x",
            "cat \"$HOME/$x\"",
            "HOME=/x; cat ~/a",
            "cat x > ~/a",
        ] {
            assert_eq!(split(script), None, "{script}");
        }
        assert_eq!(split_in_home("cat ~/a", "/home/a b"), None);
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

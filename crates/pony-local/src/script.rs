//! Reads the command that starts a server out of a script or a pasted text.

use std::path::Path;

use pony_protocol::daemon::ServerCommand;

/// Finds the command in `text`. `folder` is where the script is, which it can refer to.
pub fn read_command(text: &str, folder: Option<&Path>) -> Result<ServerCommand, String> {
    let mut commands = Vec::new();
    for line in join_lines(text) {
        let line = line.trim().trim_start_matches(['@', '&']).trim_start();
        let first = line
            .split_whitespace()
            .next()
            .unwrap_or_default()
            .to_lowercase();
        let other = [
            "", "rem", "echo", "title", "set", "cd", "setlocal", "pause", "exit", "$",
        ];
        if other.contains(&first.as_str()) || line.starts_with(['#', ':']) {
            continue;
        }
        commands.push(words(&in_folder(line, folder)));
    }
    let is_server = |word: &String| {
        let name = word
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(word)
            .to_lowercase();
        name.trim_end_matches(".exe") == "llama-server"
    };
    // It can come after another program, such as `start` or `env`.
    let found = commands.iter().find_map(|words| {
        let at = words.iter().position(is_server)?;
        Some(&words[at..])
    });
    let [program, args @ ..] = found
        .or(commands.first().map(Vec::as_slice))
        .unwrap_or_default()
    else {
        return Err("There is no command in this text.".into());
    };
    Ok(ServerCommand {
        program: program.clone(),
        args: args.to_vec(),
    })
}

/// Puts lines together that end with the sign for this in cmd, a Unix shell or PowerShell.
fn join_lines(text: &str) -> Vec<String> {
    let mut lines = Vec::new();
    let mut open = String::new();
    for line in text.lines() {
        let line = line.trim_end();
        match line.strip_suffix(['^', '\\', '`']) {
            Some(start) => {
                open.push_str(start);
                open.push(' ');
            }
            None => lines.push(std::mem::take(&mut open) + line),
        }
    }
    lines.push(open);
    lines
}

fn in_folder(line: &str, folder: Option<&Path>) -> String {
    let Some(folder) = folder else {
        return line.into();
    };
    let folder = folder.display().to_string();
    // Only this one brings the sign at its end.
    let with_end = match folder.contains('\\') {
        true => format!("{folder}\\"),
        false => format!("{folder}/"),
    };
    line.replace("%~dp0", &with_end)
        .replace("$PSScriptRoot", &folder)
}

/// Splits a command at spaces outside of quotes. Backslashes are kept, because they are in the
/// paths of Windows.
fn words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in line.chars() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            // What follows is not for the server.
            None if ['|', '>', '<', '&', ';'].contains(&c) => {
                // The number of an output, as in `2>&1`.
                word = word.filter(|word| c != '>' || !["1", "2"].contains(&word.as_str()));
                break;
            }
            None => word.get_or_insert_default().push(c),
        }
    }
    words.extend(word);
    words.retain(|word| !["%*", "$@", "$args"].contains(&word.as_str()));
    words
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_windows_script_is_read() {
        let text = "@echo off\r\nrem \"C:\\old\\llama-server.exe\" -m x\r\ntitle Glimmer (llama-server, port 8080)\r\n\
                    \"%~dp0llama-server.exe\" ^\r\n  -m \"%~dp0models\\My Model.gguf\" ^\r\n  \
                    --port 8080 --parallel 2 ^\r\n  --temp 1.0 %*\r\n";
        let command = read_command(text, Some(Path::new(r"C:\llama"))).unwrap();
        assert_eq!(command.program, r"C:\llama\llama-server.exe");
        let args = [
            "-m",
            r"C:\llama\models\My Model.gguf",
            "--port",
            "8080",
            "--parallel",
            "2",
            "--temp",
            "1.0",
        ];
        assert_eq!(command.args, args);
    }

    #[test]
    fn a_pasted_command_is_read() {
        let text =
            "CUDA_VISIBLE_DEVICES=0 llama-server -m a.gguf \\\n  -c 32768 --jinja 2>&1 | tee log";
        let command = read_command(text, None).unwrap();
        assert_eq!(command.program, "llama-server");
        assert_eq!(command.args, ["-m", "a.gguf", "-c", "32768", "--jinja"]);
        let other = read_command("ollama serve", None).unwrap();
        assert_eq!(
            (other.program.as_str(), &other.args[..]),
            ("ollama", &["serve".to_owned()][..])
        );
        assert!(read_command("# nothing\n", None).is_err());
    }
}

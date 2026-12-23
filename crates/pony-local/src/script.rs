//! Reads the command that starts a server out of a script or a pasted text, and works out how to
//! reach the model that it serves.

use std::{collections::BTreeMap, env, path::Path};

use pony_protocol::daemon::ServerCommand;
use serde_json::json;

use crate::{ServerProgram, stem};

/// What Pony gives Ollama. Its own default is 4096 tokens on most cards, which is less than an agent
/// needs for its first message.
const OLLAMA_CONTEXT: u64 = 32_768;
const OLLAMA_SIZE: &str = "OLLAMA_CONTEXT_LENGTH";
/// The variables of the system that can be in a path.
const FOLDERS: [&str; 5] = ["HOME", "USERPROFILE", "LOCALAPPDATA", "APPDATA", "USER"];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Llama,
    Ollama,
    LmStudio,
    Vllm,
    /// Another one, with the port that it takes by itself.
    Other(u16),
}

impl Kind {
    /// The server that a word of a command names: a program, a Python module or an image.
    fn of(word: &str) -> Option<Self> {
        if word.starts_with('-') {
            return None;
        }
        let name = stem(word);
        Some(match name.split(':').next().unwrap_or(&name) {
            "llama-server" | "llama.cpp" => Self::Llama,
            "ollama" => Self::Ollama,
            "lms" => Self::LmStudio,
            "vllm" | "vllm-openai" | "vllm.entrypoints.openai.api_server" => Self::Vllm,
            "sglang" | "sglang.launch_server" => Self::Other(30_000),
            "llama_cpp.server" => Self::Other(8000),
            "text-generation-launcher" => Self::Other(3000),
            "mlx_lm.server" | "mlx_lm" | "local-ai" | "localai" | "ramalama" | "llama-swap" => {
                Self::Other(8080)
            }
            name if name.starts_with("koboldcpp") => Self::Other(5001),
            _ => return None,
        })
    }

    fn port(self) -> u16 {
        match self {
            Self::Llama => 8080,
            Self::Ollama => 11_434,
            Self::LmStudio => 1234,
            Self::Vllm => 8000,
            Self::Other(port) => port,
        }
    }
}

struct Found {
    words: Vec<String>,
    /// Which word names the server.
    server: Option<(usize, Kind)>,
}

/// Everything in the text that matters.
#[derive(Default)]
struct Script {
    commands: Vec<Found>,
    env: BTreeMap<String, String>,
    folder: Option<String>,
    /// Whether the command only works together with the rest of the text.
    needs_shell: bool,
    /// The lines that do something, for a shell.
    lines: Vec<String>,
}

/// Finds the command in `text`, and makes the settings of a model from it. `script` is the file that
/// the text comes from.
pub fn read_command(text: &str, script: Option<&Path>) -> Result<ServerCommand, String> {
    let script = script.map(|script| script.display().to_string());
    let read = Script::read(text, folder_of(script.as_deref()));
    let by_kind = |wanted: fn(Kind) -> bool| {
        let has = |found: &&Found| found.server.is_some_and(|(_, kind)| wanted(kind));
        read.commands.iter().find(has)
    };
    let starts = |found: &&Found| {
        found
            .words
            .windows(2)
            .any(|pair| pair == ["server", "start"])
    };
    let found = by_kind(|kind| kind == Kind::Llama)
        .or_else(|| read.commands.iter().find(starts))
        .or_else(|| by_kind(|_| true))
        .or(read.commands.first())
        .ok_or("There is no command in this text.")?;
    let kind = found.server.map(|(_, kind)| kind);
    let has_model = |name: &&str| !name.starts_with('-');

    let mut words = found.words.clone();
    let mut env = read.env.clone();
    let mut notes = Vec::new();
    let mut stop = Vec::new();
    let mut context: Option<u64> = None;
    let mut model = None;
    let mut port = kind.map_or(8080, Kind::port);
    let mut needs_shell = read.needs_shell;
    let container = ["docker", "podman", "nerdctl"].contains(&stem(&words[0]).as_str())
        && words.iter().any(|word| word == "run");

    if let Some(given) = option(&words, &["--port"]) {
        port = given.parse().unwrap_or(port);
    }
    match kind {
        Some(Kind::Ollama) if !container => {
            // Every way to run a model needs the server, which has all of them.
            needs_shell = false;
            let mut all = read.commands.iter().map(|found| &found.words);
            model = all.find_map(|words| {
                let at = words.iter().position(|word| word == "run")?;
                let mut rest = words[at + 1..].iter().map(String::as_str);
                rest.find(has_model).map(String::from)
            });
            let end = found.server.map_or(0, |(at, _)| at);
            words.truncate(end + 1);
            words.push("serve".into());
            if let Some((_, given)) = env
                .get("OLLAMA_HOST")
                .and_then(|host| host.rsplit_once(':'))
            {
                port = given.trim_end_matches('/').parse().unwrap_or(port);
            }
            let size = env.entry(OLLAMA_SIZE.into());
            context = size.or_insert(OLLAMA_CONTEXT.to_string()).parse().ok();
            notes.push(format!(
                "Ollama gets {OLLAMA_SIZE}, because its own default is too small for an agent on most \
                 cards. If Ollama runs already, Pony uses it as it is. Then set the context length in \
                 Ollama's own settings to the same."
            ));
        }
        Some(Kind::LmStudio) => {
            let Some(at) = words.iter().position(|word| word == "start") else {
                return Err(
                    "Add `lms server start` to the command. It starts the server of LM \
                            Studio, which loads a model when Pony asks for it."
                        .into(),
                );
            };
            let load = read
                .commands
                .iter()
                .find(|found| found.words.iter().any(|word| word == "load"));
            model = load.and_then(|load| {
                let at = load.words.iter().position(|word| word == "load")?;
                let mut rest = load.words[at + 1..].iter().map(String::as_str);
                let named = option(&load.words, &["--identifier"]);
                named.or(rest.find(has_model)).map(String::from)
            });
            if option(&words, &["--port"]).is_none() && !needs_shell {
                words.splice(at + 1..at + 1, ["--port".into(), port.to_string()]);
            }
            stop = ["lms", "server", "stop"].map(String::from).to_vec();
        }
        Some(Kind::Llama) => {}
        _ => {
            let first = |at: usize| words.get(at).map(String::as_str).filter(has_model);
            let served = option(&words, &["--served-model-name"]);
            let named = option(&words, &["--model", "--model-path"]);
            let after = words.iter().position(|word| word == "serve");
            let after = after.filter(|_| kind == Some(Kind::Vllm));
            model = served
                .or(named)
                .or(after.and_then(|at| first(at + 1)))
                .map(String::from);
            // It calls its model by another name.
            if kind == Some(Kind::Other(5001)) {
                model = None;
            }
        }
    }
    if kind == Some(Kind::Vllm) && !words.iter().any(|word| word == "--enable-auto-tool-choice") {
        notes.push(
            "vLLM only lets a model use tools with --enable-auto-tool-choice and the right \
             --tool-call-parser. Add both to the options."
                .into(),
        );
    }
    if container && !needs_shell {
        port = published(&words).unwrap_or(port);
        // There is no terminal, and docker refuses to go on without one.
        words.retain(|word| {
            !["-it", "-ti", "-t", "-i", "--tty", "--interactive"].contains(&word.as_str())
        });
        let name = option(&words, &["--name"]).map(String::from);
        let name = name.unwrap_or_else(|| {
            let name = format!("pony-{port}");
            let at = words.iter().position(|word| word == "run").unwrap_or(0);
            let new = ["--rm", "--name", &name].map(String::from);
            let known = usize::from(words.iter().any(|word| word == "--rm"));
            words.splice(at + 1..at + 1, new.into_iter().skip(known));
            name
        });
        stop = vec![words[0].clone(), "stop".into(), name];
    }
    if kind.is_none() {
        notes.push(format!(
            "Pony does not know this server. Check that its port is {port}, which API it has, and what \
             it calls the model."
        ));
    }

    let mut folder = read.folder.as_deref();
    if kind == Some(Kind::Llama) {
        needs_shell = false;
    } else {
        folder = folder.or(folder_of(script.as_deref()));
    }
    if needs_shell {
        // The text sets them itself.
        env.retain(|name, _| name == OLLAMA_SIZE && !read.env.contains_key(name));
        words = match &script {
            Some(script) => run_script(script),
            None => in_shell(&read.lines.join(" && ")),
        };
        folder = folder.filter(|_| script.is_some());
    }
    let is_llama = kind == Some(Kind::Llama);
    let mut server = json!({ "program": words[0], "args": words[1..] });
    if !env.is_empty() {
        server["env"] = json!(env);
    }
    if let Some(folder) = folder {
        server["folder"] = folder.into();
    }
    if !stop.is_empty() {
        server["stop"] = stop.into();
    }
    let version = if is_llama { "" } else { "/v1" };
    let mut table = json!({ "base_url": format!("http://127.0.0.1:{port}{version}"),
        "server": server });
    if !is_llama {
        table["provider"] = "openai".into();
    }
    if let Some(context) = context {
        table["context_tokens"] = context.into();
    }
    if let Some(model) = &model {
        table["model"] = model.as_str().into();
    }
    // The settings have to accept it later.
    let _: ServerProgram =
        serde_json::from_value(table["server"].clone()).map_err(|error| error.to_string())?;
    let file = option(&words, &["-m", "--model"]);
    let file = file.filter(|file| is_llama || file.to_lowercase().ends_with(".gguf"));
    let name = script.or(model).or(file.map(String::from));
    Ok(ServerCommand {
        name: name.unwrap_or_else(|| stem(&words[0])),
        table,
        notes,
    })
}

fn folder_of(script: Option<&str>) -> Option<&str> {
    script?.rsplit_once(['/', '\\']).map(|(folder, _)| folder)
}

/// The value of an option, after it or behind a `=`. The last one counts.
fn option<'a>(words: &'a [String], names: &[&str]) -> Option<&'a str> {
    let value = |(at, word): (usize, &'a String)| {
        if names.contains(&word.as_str()) {
            return words.get(at + 1).map(String::as_str);
        }
        let (name, value) = word.split_once('=')?;
        names.contains(&name).then_some(value)
    };
    words.iter().enumerate().rev().find_map(value)
}

/// The port of this computer that leads into a container, as in `-p 127.0.0.1:8000:8000`.
fn published(words: &[String]) -> Option<u16> {
    let short = |word: &'_ String| {
        let ports = word.strip_prefix("-p")?;
        (!ports.is_empty() && !ports.starts_with("ort")).then(|| ports.to_owned())
    };
    let ports = option(words, &["-p", "--publish"]).map(String::from);
    let ports = ports.or(words.iter().find_map(short))?;
    ports.rsplit(':').nth(1)?.parse().ok()
}

fn run_script(script: &str) -> Vec<String> {
    let lower = script.to_lowercase();
    let start: &[&str] = match () {
        () if lower.ends_with(".cmd") || lower.ends_with(".bat") => &[],
        () if lower.ends_with(".ps1") => &[
            "powershell",
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
        ],
        () => &["bash"],
    };
    let start = start.iter().copied();
    start.chain([script]).map(String::from).collect()
}

fn in_shell(text: &str) -> Vec<String> {
    let shell = if cfg!(windows) {
        ["cmd", "/c", text]
    } else {
        ["bash", "-c", text]
    };
    shell.map(String::from).to_vec()
}

impl Script {
    fn read(text: &str, folder: Option<&str>) -> Self {
        let mut script = Self::default();
        let mut variables: BTreeMap<String, String> = BTreeMap::new();
        let mut used = Vec::new();
        for line in join_lines(text) {
            let line = line.trim().trim_start_matches('@').trim_start();
            if line.is_empty() || line.starts_with(['#', ':']) {
                continue;
            }
            let first = line.split_whitespace().next().unwrap_or_default();
            let first = first.to_lowercase();
            let silent = [
                "rem", "echo", "title", "setlocal", "pause", "exit", "$", "clear", "cls",
            ];
            if silent.contains(&first.as_str()) {
                continue;
            }
            let line = in_folder(line, folder);
            script.lines.push(line.clone());
            for part in parts(&line) {
                let part = expand(
                    part.trim().trim_start_matches('&').trim(),
                    &variables,
                    &mut used,
                );
                if let Some((name, value)) = assignment(&part) {
                    if !is_open(&value) {
                        variables.insert(name, value);
                    } else {
                        script.needs_shell = true;
                    }
                    continue;
                }
                script.add(&part, folder, &mut variables);
            }
        }
        script.needs_shell |= script.commands.len() > 1;
        variables.retain(|name, _| !used.contains(name));
        script.env = variables;
        script
    }

    fn add(&mut self, part: &str, folder: Option<&str>, env: &mut BTreeMap<String, String>) {
        let mut words = words(part);
        if words.first().is_some_and(|word| word == "env") {
            words.remove(0);
        }
        while let Some((name, value)) = words.first().and_then(|word| pair(word)) {
            env.insert(name, value);
            words.remove(0);
        }
        let Some(first) = words.first().map(|word| stem(word)) else {
            return;
        };
        match first.as_str() {
            "cd" | "pushd" => {
                let to = words.iter().skip(1).find(|word| *word != "/d");
                let to = to.map_or("", String::as_str).trim_end_matches(['/', '\\']);
                let is_absolute = to.starts_with(['/', '\\']) || to.get(1..2) == Some(":");
                if part.contains("dirname") || folder == Some(to) {
                    self.folder = folder.map(String::from);
                } else if is_absolute {
                    self.folder = Some(to.into());
                } else {
                    self.needs_shell = true;
                }
                return;
            }
            "start" | "call" | "nohup" | "exec" => {
                words.remove(0);
                // `start "a title" /b program`
                while words.first().is_some_and(|word| {
                    word.is_empty() || (first == "start" && word.starts_with('/') && word.len() < 9)
                }) {
                    words.remove(0);
                }
            }
            _ => {}
        }
        let Some(first) = words.first().map(|word| stem(word)) else {
            return;
        };
        let prepares = [
            "source", ".", "set", "export", "activate", "sleep", "timeout", "chcp",
        ];
        let activates = words.get(1).is_some_and(|word| word == "activate");
        if prepares.contains(&first.as_str()) || first == "activate.bat" || activates {
            self.needs_shell |= first != "chcp";
            return;
        }
        let server = words
            .iter()
            .enumerate()
            .find_map(|(at, word)| Some((at, Kind::of(word)?)));
        self.needs_shell |= words.iter().any(|word| is_open(word));
        self.commands.push(Found { words, server });
    }
}

/// Writes a word so that [`read_command`] reads it as one again.
pub fn quote(word: &str) -> String {
    let special = |c: char| c.is_whitespace() || "|<>&;'\"".contains(c);
    match word.contains(special) || word.is_empty() {
        true if word.contains('"') => format!("'{word}'"),
        true => format!("\"{word}\""),
        false => word.into(),
    }
}

/// Whether a text has something in it that only a shell can fill in.
fn is_open(text: &str) -> bool {
    let percent = text.split('%').nth(1);
    let percent = percent.is_some_and(|name| text.matches('%').count() > 1 && is_name(name));
    let dollar = text.split('$').skip(1);
    percent
        || text.contains('`')
        || dollar
            .into_iter()
            .any(|rest| rest.starts_with(|c: char| c.is_alphabetic() || "({_".contains(c)))
}

fn is_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(|c: char| c.is_ascii_digit())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn pair(word: &str) -> Option<(String, String)> {
    let (name, value) = word.split_once('=')?;
    is_name(name).then(|| (name.into(), value.into()))
}

/// A line that only sets a variable, in cmd, a Unix shell or PowerShell.
fn assignment(line: &str) -> Option<(String, String)> {
    let (first, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
    let unquoted = |text: &str| text.trim().trim_matches(['"', '\'']).to_owned();
    if first.eq_ignore_ascii_case("set") {
        // Its value goes on until the end of the line.
        return pair(&unquoted(rest));
    }
    let shell = line.strip_prefix("$env:").or(line.strip_prefix('$'));
    if let Some((name, value)) = shell.and_then(|rest| rest.split_once('=')) {
        return is_name(name.trim()).then(|| (name.trim().into(), unquoted(value)));
    }
    let words = words(if first == "export" { rest } else { line });
    match &words[..] {
        [only] => pair(only),
        _ => None,
    }
}

/// Puts in the variables that the text has set, and the user's folders.
fn expand(line: &str, variables: &BTreeMap<String, String>, used: &mut Vec<String>) -> String {
    let mut line = line.to_owned();
    let folders = FOLDERS
        .iter()
        .filter(|name| !variables.contains_key(**name));
    let folders = folders.filter_map(|name| Some(((*name).to_owned(), env::var(name).ok()?)));
    let mut all: Vec<_> = variables.clone().into_iter().chain(folders).collect();
    // `$MODEL` is also the start of `$MODEL_FILE`.
    all.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
    for (name, value) in all {
        let forms = [
            format!("%{name}%"),
            format!("${{{name}}}"),
            format!("$env:{name}"),
            format!("${name}"),
        ];
        for form in forms {
            // `$env:X = 1` sets it.
            let sets = line.starts_with(&form) && line[form.len()..].trim_start().starts_with('=');
            if line.contains(&form) && !sets {
                line = line.replace(&form, &value);
                used.push(name.clone());
            }
        }
    }
    if let Ok(home) = env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
        line = line.replace(" ~/", &format!(" {home}/"));
    }
    line
}

/// Splits a line into its commands.
fn parts(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let (mut start, mut quote, mut last) = (0, None, ' ');
    for (at, c) in line.char_indices() {
        match quote {
            Some(open) if c == open => quote = None,
            Some(_) => {}
            None if c == '"' || c == '\'' => quote = Some(c),
            // Not the one in `2>&1`.
            None if c == ';' || (c == '&' && last != '>') => {
                parts.push(&line[start..at]);
                start = at + 1;
            }
            None => {}
        }
        last = c;
    }
    parts.push(&line[start..]);
    parts.retain(|part| !part.trim().is_empty());
    parts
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

fn in_folder(line: &str, folder: Option<&str>) -> String {
    let Some(folder) = folder else {
        return line.into();
    };
    // Only this one brings the sign at its end.
    let with_end = match folder.contains('\\') {
        true => format!("{folder}\\"),
        false => format!("{folder}/"),
    };
    line.replace("%~dp0", &with_end)
        .replace("$PSScriptRoot", folder)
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
    use serde_json::Value;

    use super::*;

    /// The command in a text, and its table without the server.
    fn read(text: &str) -> (Value, Value) {
        let mut table = read_command(text, None).unwrap().table;
        let server = table["server"].take();
        table.as_object_mut().unwrap().remove("server");
        (server, table)
    }

    #[test]
    fn a_windows_script_is_read() {
        let text = "@echo off\r\nrem \"C:\\old\\llama-server.exe\" -m x\r\ntitle Glimmer (llama-server, port 8080)\r\n\
                    set MODEL=My Model.gguf\r\nset CUDA_VISIBLE_DEVICES=0\r\ncd /d \"%~dp0\"\r\n\
                    \"%~dp0llama-server.exe\" ^\r\n  -m \"%~dp0models\\%MODEL%\" ^\r\n  \
                    --port 8081 --parallel 2 ^\r\n  --temp 1.0 %*\r\npause\r\n";
        let command = read_command(text, Some(Path::new(r"C:\llama\start.cmd"))).unwrap();
        let args = [
            "-m",
            r"C:\llama\models\My Model.gguf",
            "--port",
            "8081",
            "--parallel",
            "2",
            "--temp",
            "1.0",
        ];
        let server = json!({ "program": r"C:\llama\llama-server.exe", "args": args,
            "env": { "CUDA_VISIBLE_DEVICES": "0" }, "folder": r"C:\llama" });
        let table = json!({ "base_url": "http://127.0.0.1:8081", "server": server });
        assert_eq!(command.table, table);
        assert_eq!(command.name, r"C:\llama\start.cmd");
    }

    #[test]
    fn a_pasted_command_is_read() {
        let text =
            "CUDA_VISIBLE_DEVICES=0 llama-server -m a.gguf \\\n  -c 32768 --jinja 2>&1 | tee log";
        let (server, table) = read(text);
        let args = ["-m", "a.gguf", "-c", "32768", "--jinja"];
        let env = json!({ "CUDA_VISIBLE_DEVICES": "0" });
        assert_eq!(
            server,
            json!({ "program": "llama-server", "args": args, "env": env })
        );
        assert_eq!(table, json!({ "base_url": "http://127.0.0.1:8080" }));
        assert!(read_command("# nothing\n", None).is_err());
        // The other ones in front are for the server too.
        assert_eq!(read("wsl llama-server -m a.gguf").0["program"], "wsl");
    }

    #[test]
    fn ollama_is_started_as_a_server() {
        let (server, table) = read("ollama run qwen3:14b --verbose");
        let env = json!({ OLLAMA_SIZE: "32768" });
        assert_eq!(
            server,
            json!({ "program": "ollama", "args": ["serve"], "env": env })
        );
        let wanted = json!({ "base_url": "http://127.0.0.1:11434/v1", "provider": "openai",
            "model": "qwen3:14b", "context_tokens": 32768 });
        assert_eq!(table, wanted);
        let text =
            "$env:OLLAMA_HOST = \"0.0.0.0:9000\"\n$env:OLLAMA_CONTEXT_LENGTH=64000\nollama serve";
        let (server, table) = read(text);
        assert_eq!(server["env"]["OLLAMA_HOST"], "0.0.0.0:9000");
        let wanted = json!({ "base_url": "http://127.0.0.1:9000/v1", "provider": "openai",
            "context_tokens": 64000 });
        assert_eq!(table, wanted);
    }

    #[test]
    fn other_servers_are_known() {
        let cases = [
            (
                "vllm serve Qwen/Qwen3-8B --max-model-len 32768",
                8000,
                Some("Qwen/Qwen3-8B"),
            ),
            (
                "uv run vllm serve x --served-model-name=me --port=9001",
                9001,
                Some("me"),
            ),
            (
                "python -m sglang.launch_server --model-path a/b",
                30000,
                Some("a/b"),
            ),
            ("mlx_lm.server --model mlx/a", 8080, Some("mlx/a")),
            ("koboldcpp.exe --model a.gguf", 5001, None),
            ("lms server start", 1234, None),
            (
                "lms load a/b --identifier me && lms server start --port 1300",
                1300,
                Some("me"),
            ),
            ("./my-server --port 7000", 7000, None),
        ];
        for (text, port, model) in cases {
            let (_, table) = read(text);
            let url = format!("http://127.0.0.1:{port}/v1");
            assert_eq!(table["base_url"], url, "{text}");
            assert_eq!(table["model"].as_str(), model, "{text}");
        }
        assert!(read_command("lms load a", None).is_err());
        let (server, _) = read("lms server start");
        assert_eq!(server["args"], json!(["server", "start", "--port", "1234"]));
        assert_eq!(server["stop"], json!(["lms", "server", "stop"]));
    }

    #[test]
    fn a_container_can_be_stopped() {
        let text =
            "docker run -it --gpus all -p 127.0.0.1:9000:8000 vllm/vllm-openai:latest --model a/b";
        let (server, table) = read(text);
        assert_eq!(table["base_url"], "http://127.0.0.1:9000/v1");
        assert_eq!(table["model"], "a/b");
        assert_eq!(server["stop"], json!(["docker", "stop", "pony-9000"]));
        let start = json!(["run", "--rm", "--name", "pony-9000", "--gpus"]);
        assert_eq!(json!(server["args"].as_array().unwrap()[..5]), start);
        let (server, _) = read("docker run -d --name mine -p 8000:8000 vllm/vllm-openai --model a");
        assert_eq!(server["stop"], json!(["docker", "stop", "mine"]));
    }

    #[test]
    fn a_command_that_needs_the_rest_runs_in_a_shell() {
        let text = "source venv/bin/activate && vllm serve a --port 9000";
        let (server, table) = read(text);
        assert_eq!(server["args"][1], text);
        assert_eq!(table["base_url"], "http://127.0.0.1:9000/v1");
        assert_eq!(table["model"], "a");
        let script = "#!/bin/bash\ncd \"$(dirname \"$0\")\"\nsource venv/bin/activate\npython serve.py --port 9000\n";
        let table = read_command(script, Some(Path::new("/srv/start.sh")))
            .unwrap()
            .table;
        let server = json!({ "program": "bash", "args": ["/srv/start.sh"], "folder": "/srv" });
        assert_eq!(table["server"], server);
        assert_eq!(table["base_url"], "http://127.0.0.1:9000/v1");
    }
}

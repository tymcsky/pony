//! Notices a Godot test that has failed and hangs. After an error in its script, Godot goes on for
//! ever, because the script does not get to its `quit()`.

use std::{
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// How long nothing has to come after an error.
const SILENCE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });
const ERRORS: [&str; 2] = ["SCRIPT ERROR:", "Can't run project"];
/// The end of the output, in which errors are looked for.
const MAX_TAIL: usize = 16 * 1024;

pub struct Watch {
    tail: Vec<u8>,
    error: Option<String>,
    last_output: Instant,
    /// The output can go to a file instead.
    file: Option<PathBuf>,
    file_state: Option<(u64, SystemTime)>,
}

/// Whether a command runs a Godot script or a game without a window, and does so to test it.
fn is_test(script: &str) -> bool {
    let script = script.to_lowercase();
    let mut words = script.split_whitespace();
    script.contains("godot")
        && !script.contains("--editor")
        && words.any(|word| ["--script", "-s", "--headless"].contains(&word))
}

/// What the result of such a command says when the time is up.
pub fn hint(script: &str) -> &'static str {
    match is_test(script) {
        true => {
            " Godot does not end by itself if its script fails before quit(). If you expected it to \
             end, look at its whole output, not only at some lines of it."
        }
        false => "",
    }
}

impl Watch {
    /// `None` if this is no such command.
    pub fn of(script: &str, root: &Path) -> Option<Self> {
        let file = output_file(script).map(|file| root.join(file));
        is_test(script).then(|| Watch {
            tail: Vec::new(),
            error: None,
            last_output: Instant::now(),
            file_state: file.as_deref().and_then(state),
            file,
        })
    }

    pub fn read(&mut self, chunk: &[u8]) {
        self.last_output = Instant::now();
        // The old PowerShell writes files with two bytes for each letter.
        self.tail.extend(chunk.iter().filter(|byte| **byte != 0));
        let extra = self.tail.len().saturating_sub(MAX_TAIL);
        self.tail.drain(..extra);
        let text = String::from_utf8_lossy(&self.tail);
        let is_error = |line: &&str| ERRORS.iter().any(|error| line.contains(error));
        if let Some(line) = text.lines().rfind(is_error) {
            self.error = Some(line.trim().chars().take(300).collect());
        }
    }

    /// The error, if nothing has come since then for some time.
    pub fn hangs(&mut self) -> Option<String> {
        self.read_file();
        let is_silent = self.last_output.elapsed() >= SILENCE;
        self.error.clone().filter(|_| is_silent)
    }

    fn read_file(&mut self) {
        let Some(path) = &self.file else { return };
        let now = state(path);
        // What is in there from an earlier run does not count.
        if now.is_none() || now == self.file_state {
            return;
        }
        self.file_state = now;
        let len = now.map_or(0, |(len, _)| len);
        let mut end = Vec::new();
        let read = File::open(path).and_then(|mut file| {
            file.seek(SeekFrom::Start(len.saturating_sub(MAX_TAIL as u64)))?;
            file.take(MAX_TAIL as u64).read_to_end(&mut end)
        });
        if read.is_ok() {
            self.read(&end);
        }
    }
}

fn state(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = path.metadata().ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// The file in `program > file`, if its name is plain.
fn output_file(script: &str) -> Option<&str> {
    let is_redirect = |word: &&str| [">", "1>", "*>", "&>", ">>"].contains(word);
    let mut words = script.split_whitespace();
    words.find(is_redirect)?;
    let file = words.next()?.trim_end_matches(';');
    let file = file.trim_matches(['\'', '"']);
    (!file.is_empty() && !file.contains(['$', '&', '`', '\'', '"'])).then_some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_godot_tests_are_watched() {
        let is_watched = |script| Watch::of(script, Path::new(".")).is_some();
        assert!(is_watched(
            r#"& "$env:PONY_TOOLS\Godot_v4.exe" --headless --script t.gd"#
        ));
        assert!(is_watched("godot -s t.gd"));
        for script in ["godot --path .", "godot --editor --headless", "cargo test"] {
            assert!(!is_watched(script), "{script}");
        }
    }

    #[test]
    fn an_error_counts_only_when_nothing_follows() {
        let mut watch = Watch::of("godot -s t.gd", Path::new(".")).unwrap();
        watch.read(b"SCRIPT ER");
        watch.read(b"ROR: Assertion failed.\n   at: _init\n");
        assert_eq!(watch.hangs(), None);
        watch.last_output = Instant::now() - SILENCE;
        assert_eq!(
            watch.hangs().as_deref(),
            Some("SCRIPT ERROR: Assertion failed.")
        );
        watch.read(b"wave 2\n");
        assert_eq!(watch.hangs(), None);
    }

    #[test]
    fn output_in_a_file_is_found() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("out.txt");
        std::fs::write(&path, "SCRIPT ERROR: old").unwrap();
        let script = "godot -s t.gd > out.txt 2>&1; echo $LASTEXITCODE";
        let mut watch = Watch::of(script, folder.path()).unwrap();
        watch.last_output = Instant::now() - SILENCE;
        assert_eq!(watch.hangs(), None);
        let wide: Vec<_> = "SCRIPT ERROR: new\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&path, wide).unwrap();
        assert_eq!(watch.hangs(), None);
        watch.last_output = Instant::now() - SILENCE;
        assert_eq!(watch.hangs().as_deref(), Some("SCRIPT ERROR: new"));
    }
}

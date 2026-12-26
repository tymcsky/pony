//! Reads the errors that a compiler wrote.

use std::path::Path;

/// An error in the code.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    /// From the folder of the project.
    pub file: String,
    pub line: usize,
    pub message: String,
    /// What is in this line.
    code: String,
}

impl Fault {
    /// Whether this is the same error, which may have moved to another line.
    pub fn is_same(&self, other: &Self) -> bool {
        (&self.file, &self.message, &self.code) == (&other.file, &other.message, &other.code)
    }

    /// For the model.
    pub fn in_words(&self) -> String {
        let Fault {
            file,
            line,
            message,
            code,
        } = self;
        match code.is_empty() {
            true => format!("{file}:{line}: {message}"),
            false => format!("{file}:{line}: {message}\n    {code}"),
        }
    }
}

/// The errors in what `command` wrote, each of them once. A compiler names files from its own folder or from one
/// above, and only those of the project count.
pub fn all(output: &str, root: &Path, changed: &str) -> Vec<Fault> {
    let mut faults: Vec<Fault> = Vec::new();
    for (name, line, message) in output.lines().filter_map(read) {
        let Some(fault) = locate(name, line, message, root, changed) else {
            continue;
        };
        // The tests of a crate contain its code a second time.
        if !faults.contains(&fault) {
            faults.push(fault);
        }
    }
    faults
}

fn locate(name: &str, line: usize, message: &str, root: &Path, changed: &str) -> Option<Fault> {
    let changed = root.join(changed);
    let folders = changed.ancestors().skip(1);
    let mut inside = folders.take_while(|folder| folder.starts_with(root));
    let name = name.trim_start_matches("./");
    let path = inside
        .find(|folder| folder.join(name).is_file())?
        .join(name);
    let file = path.strip_prefix(root).ok()?;
    // A file that is no text has no line to show.
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let code = text.lines().nth(line.checked_sub(1)?).unwrap_or_default();
    Some(Fault {
        file: file.to_string_lossy().replace('\\', "/"),
        line,
        message: message.into(),
        code: code.trim().chars().take(200).collect(),
    })
}

/// Reads `a.rs:1:2: error[E1]: message`, `a.ts(1,2): error TS1: message` and `vet: ./a.go:1:2: message`.
fn read(line: &str) -> Option<(&str, usize, &str)> {
    let line = line.strip_prefix("vet: ").unwrap_or(line);
    if let Some((place, message)) = line.split_once("): error ") {
        let (file, place) = place.rsplit_once('(')?;
        let line = place.split(',').next()?.parse().ok()?;
        return Some((file, line, message));
    }
    let (place, message) = line.split_once(": ")?;
    let (place, _column) = place
        .rsplit_once(':')
        .filter(|(_, column)| column.parse::<usize>().is_ok())?;
    let (file, line) = place.rsplit_once(':')?;
    let line = line.parse().ok()?;
    if file.ends_with(".rs") {
        // The others are warnings and notes.
        let message = message.strip_prefix("error")?;
        return Some((file, line, message.trim_start_matches(": ")));
    }
    Some((file, line, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_read_from_each_compiler() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        write("lib/src/a.rs", "mod b;\n  let x: u8 = f(\"\");\n");
        write("ui/a.ts", "let n: number = '';\n");
        write("a.go", "package a\n");
        let found = |output: &str, changed: &str| {
            let faults = all(output, dir.path(), changed);
            faults.iter().map(Fault::in_words).collect::<Vec<_>>()
        };

        let rust = "    Checking lib v0.1.0\n\
                    lib/src/a.rs:1:1: warning: unused\n\
                    lib/src/a.rs:2:15: error[E0308]: mismatched types: expected `u8`\n\
                    lib/src/a.rs:2:15: error[E0308]: mismatched types: expected `u8`\n\
                    /rustc/abc/library/core/src/a.rs:2:1: error: elsewhere\n\
                    error: could not compile `lib` (lib) due to 1 previous error\n";
        assert_eq!(
            found(rust, "lib/src/b.rs"),
            ["lib/src/a.rs:2: [E0308]: mismatched types: expected `u8`\n    let x: u8 = f(\"\");"]
        );
        let typescript = "a.ts(1,5): error TS2322: Type 'string' is not assignable.\n  More.\n";
        assert_eq!(
            found(typescript, "ui/src/b.ts"),
            ["ui/a.ts:1: TS2322: Type 'string' is not assignable.\n    let n: number = '';"]
        );
        let go = "# example.com/a\nvet: ./a.go:1:9: undefined: x\n";
        assert_eq!(found(go, "b.go"), ["a.go:1: undefined: x\n    package a"]);
    }
}

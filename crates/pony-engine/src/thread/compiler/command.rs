//! Finds the command that checks the code of a file and all that uses it, without making a program.

use std::path::Path;

/// In a language without a compiler, the checks after each edit have to do. `None` also if the project does not
/// say how it is compiled.
pub fn find(root: &Path, file: &str) -> Option<String> {
    let of_folder: fn(&Path, &Path) -> Option<String> = match file.rsplit_once('.')?.1 {
        "rs" => rust,
        "go" => go,
        "ts" | "tsx" | "mts" | "cts" => typescript,
        _ => return None,
    };
    let file = root.join(file);
    let folders = file.ancestors().skip(1);
    let mut inside = folders.take_while(|folder| folder.starts_with(root));
    let (folder, command) =
        inside.find_map(|folder| of_folder(folder, root).map(|command| (folder, command)))?;
    if folder == root {
        return Some(command);
    }
    let folder = quoted(folder)?;
    Some(format!("cd {folder}; {command}"))
}

/// Other packages can use what changed, so all of them are checked. Nothing is downloaded for this.
fn rust(folder: &Path, _: &Path) -> Option<String> {
    let command =
        "cargo check --workspace --all-targets --keep-going --offline --message-format short";
    folder.join("Cargo.toml").exists().then(|| command.into())
}

/// Unlike `go build`, this looks at the tests too, and never leaves a program behind.
fn go(folder: &Path, _: &Path) -> Option<String> {
    let command = "go vet ./...";
    folder.join("go.mod").exists().then(|| command.into())
}

/// Only with the compiler of the project itself, because another version finds other errors.
fn typescript(folder: &Path, root: &Path) -> Option<String> {
    let config = std::fs::read_to_string(folder.join("tsconfig.json")).ok()?;
    let compiler = folder
        .ancestors()
        .take_while(|folder| folder.starts_with(root))
        .map(|folder| folder.join("node_modules/typescript/bin/tsc"))
        .find(|path| path.exists())?;
    // Such a file often only names the others, and then there is nothing to check in it.
    let is_split = config.contains("\"references\"") && folder.join("tsconfig.app.json").exists();
    let project = if is_split {
        " -p tsconfig.app.json"
    } else {
        ""
    };
    let compiler = quoted(&compiler)?;
    Some(format!("node {compiler}{project} --noEmit --pretty false"))
}

/// For any shell. `None` for the rare path that would need more than quotes.
fn quoted(path: &Path) -> Option<String> {
    let path = path.to_str().filter(|path| !path.contains('\''))?;
    Some(format!("'{path}'"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_fits_the_file_and_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        let command = |file: &str| find(dir.path(), file).unwrap_or_default();
        assert_eq!(command("src/a.rs"), "");
        write("Cargo.toml", "");
        assert!(command("src/a.rs").starts_with("cargo check "));
        assert_eq!(command("src/a.py"), "");

        write("tool/go.mod", "");
        assert_eq!(command("a.go"), "");
        assert!(command("tool/sub/a.go").ends_with("tool'; go vet ./..."));

        write("ui/tsconfig.json", "{}");
        assert_eq!(command("ui/src/a.ts"), "");
        write("node_modules/typescript/bin/tsc", "");
        let found = command("ui/src/a.ts");
        assert!(
            found.ends_with("bin/tsc' --noEmit --pretty false"),
            "{found}"
        );
        write("ui/tsconfig.json", r#"{"files": [], "references": []}"#);
        write("ui/tsconfig.app.json", "{}");
        assert!(command("ui/src/a.ts").contains(" -p tsconfig.app.json "));
    }
}

//! Finding out which file a path really means.

use std::{
    ffi::OsString,
    io,
    path::{Component, Path, PathBuf},
};

/// Longer ones do not work everywhere.
const MAX_NAME_BYTES: usize = 120;

/// Like [`std::fs::canonicalize`], but without the `\\?\` prefix that Windows adds.
pub fn canonical(path: &Path) -> io::Result<PathBuf> {
    let path = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    if let Some(text) = path.to_str()
        && let Some(rest) = text.strip_prefix(r"\\?\")
        && rest.as_bytes().get(1) == Some(&b':')
    {
        return Ok(PathBuf::from(rest));
    }
    Ok(path)
}

/// Resolves a path that may not exist yet. Links are followed in the part that exists, so the
/// result shows where a write would really end up.
pub fn resolve(root: &Path, path: &str) -> Result<PathBuf, String> {
    if path.is_empty() {
        return Err("The path is empty.".into());
    }
    if path.contains('\0') {
        return Err("The path contains a null character.".into());
    }
    let full = root.join(path);
    if cfg!(windows) && is_device_path(&full) {
        return Err(format!(
            "{path} is a device path or an alternate data stream."
        ));
    }
    if cfg!(windows) && is_elsewhere(root, &full) {
        return Err(format!(
            "{path} is on another computer. Only a command can use it, if the person allows that."
        ));
    }
    let mut existing = full.as_path();
    let mut missing: Vec<OsString> = Vec::new();
    loop {
        match canonical(existing) {
            Ok(mut resolved) => {
                resolved.extend(missing.iter().rev());
                return Ok(resolved);
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                // A dangling link would send the write somewhere we cannot check.
                if existing.is_symlink() {
                    return Err(format!("{path} goes through a broken symbolic link."));
                }
                let name = match existing.components().next_back() {
                    Some(Component::Normal(name)) => name.to_owned(),
                    _ => return Err(format!("{path} does not exist.")),
                };
                // Windows would leave that out, and so change another file than the one checked.
                if cfg!(windows) && name.to_string_lossy().ends_with(['.', ' ']) {
                    return Err(format!(
                        "{path} has a name that ends with a dot or a space."
                    ));
                }
                missing.push(name);
                existing = existing
                    .parent()
                    .ok_or_else(|| format!("{path} does not exist."))?;
            }
            Err(error) => return Err(format!("Cannot open {path}: {error}")),
        }
    }
}

/// Whether a path is on another computer than the project. Windows signs in there as soon as somebody
/// only asks whether the file exists, so this has to be known before the permission check.
fn is_elsewhere(root: &Path, path: &Path) -> bool {
    let share = network_share(&path.to_string_lossy());
    share.is_some() && share != network_share(&root.to_string_lossy())
}

/// The computer and the shared folder of a path such as `\\server\share\file`.
fn network_share(path: &str) -> Option<String> {
    let path = path.replace('/', r"\").to_lowercase();
    let rest = path.strip_prefix(r"\\")?;
    let rest = match rest.strip_prefix(r"?\") {
        Some(long) => long.strip_prefix(r"unc\")?,
        None => rest,
    };
    let parts: Vec<_> = rest.split('\\').filter(|part| !part.is_empty()).collect();
    Some(parts[..parts.len().min(2)].join(r"\"))
}

/// `C:\dir\file:stream`, `\\.\pipe\name` and `con.txt` are not ordinary files on Windows.
fn is_device_path(path: &Path) -> bool {
    let special = |name: &str| {
        let stem = name.split('.').next().unwrap_or(name).trim_end();
        let stem = stem.to_ascii_uppercase();
        let port = stem.strip_prefix("COM").or(stem.strip_prefix("LPT"));
        name.contains(':')
            || matches!(&*stem, "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
            || port.is_some_and(|port| port.chars().count() == 1 && port != "0")
    };
    path.to_string_lossy().starts_with(r"\\.\")
        || path
            .components()
            .any(|part| matches!(part, Component::Normal(name) if special(&name.to_string_lossy())))
}

/// A name for a new file that is like `name`, but works on every system and has no folder in it.
pub fn plain_name(name: &str) -> String {
    let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let special = |c: char| c.is_control() || "<>:\"|?*".contains(c);
    let name: String = name
        .chars()
        .map(|c| if special(c) { '_' } else { c })
        .collect();
    // Windows leaves these out at the end, and a dot at the start hides a file.
    let name = name.trim().trim_matches('.').trim_end();
    let mut start = name.len().saturating_sub(MAX_NAME_BYTES);
    while !name.is_char_boundary(start) {
        start += 1;
    }
    match &name[start..] {
        "" => "file".into(),
        name if is_device_path(Path::new(name)) => format!("_{name}"),
        name => name.into(),
    }
}

/// The path as the user would write it: relative to the project if it is inside.
pub fn display(root: &Path, path: &Path) -> String {
    match path.strip_prefix(root) {
        Ok(relative) if relative.as_os_str().is_empty() => ".".into(),
        Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
        Err(_) => path.display().to_string(),
    }
}

/// Whether a file usually holds secrets. Reading one always needs the user's permission.
pub fn is_sensitive(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_lowercase().replace('\\', "/");
    let name = lower.rsplit('/').next().unwrap_or("");
    let example = [".example", ".sample", ".template"]
        .iter()
        .any(|ending| name.ends_with(ending));
    let secret_name = name == ".env"
        || (name.starts_with(".env.") && !example)
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || name.starts_with("id_ecdsa")
        || [".pem", ".key", ".p12", ".pfx", ".keystore"]
            .iter()
            .any(|ending| name.ends_with(ending))
        || [
            ".netrc",
            "_netrc",
            ".npmrc",
            ".pypirc",
            ".git-credentials",
            "credentials",
            "credentials.json",
            "credentials.toml",
        ]
        .contains(&name);
    let secret_folder = ["/.ssh/", "/.aws/", "/.gnupg/"]
        .iter()
        .any(|folder| lower.contains(folder));
    secret_name || secret_folder
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_files_resolve_inside_their_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical(dir.path()).unwrap();
        assert_eq!(
            resolve(&root, "a/b.txt").unwrap(),
            root.join("a").join("b.txt")
        );
        assert_eq!(resolve(&root, ".").unwrap(), root);
        // Windows works such a path out from its text, and other systems do not open it.
        let up = resolve(&root, "missing/../../x");
        assert!(!up.is_ok_and(|path| path.starts_with(&root)));
        assert!(!resolve(&root, "..").unwrap().starts_with(&root));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_followed() {
        let dir = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let root = canonical(dir.path()).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join("link")).unwrap();
        std::os::unix::fs::symlink("/nonexistent/x", root.join("broken")).unwrap();
        let target = resolve(&root, "link/new.txt").unwrap();
        assert!(!target.starts_with(&root));
        assert!(resolve(&root, "broken").is_err());
    }

    #[test]
    fn other_computers_are_recognized() {
        let root = Path::new(r"C:\project");
        for path in [
            r"\\server\share\a.txt",
            "//server/share",
            r"\\?\UNC\server\share\a.txt",
            r"\\server@80\x",
        ] {
            assert!(is_elsewhere(root, Path::new(path)), "{path}");
        }
        for path in [r"C:\project\a.txt", "/home/a", r"\\?\C:\project"] {
            assert!(!is_elsewhere(root, Path::new(path)), "{path}");
        }
        // The project itself can be there.
        let root = Path::new(r"\\?\UNC\Server\share\project");
        assert!(!is_elsewhere(root, Path::new(r"\\server\share\other")));
        assert!(is_elsewhere(root, Path::new(r"\\server\private\other")));
    }

    #[cfg(windows)]
    #[test]
    fn names_that_windows_changes_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = canonical(dir.path()).unwrap();
        for path in [".pony./config.toml", "a.txt.", "a ", "//localhost/none/a"] {
            assert!(resolve(&root, path).is_err(), "{path}");
        }
        // Such a name can also mean a file that is there, which is then checked.
        std::fs::write(root.join("a.txt"), "").unwrap();
        assert_eq!(resolve(&root, "a.txt.").unwrap(), root.join("a.txt"));
    }

    #[test]
    fn devices_are_recognized() {
        for path in ["file:stream", "a/NUL", "con.txt", "com1", r"\\.\pipe\x"] {
            assert!(is_device_path(Path::new(path)), "{path}");
        }
        for path in ["a/b.txt", "console.log", "com.rs", "compat"] {
            assert!(!is_device_path(Path::new(path)), "{path}");
        }
    }

    #[test]
    fn names_of_new_files_are_harmless() {
        for (name, plain) in [
            ("Notes (1).txt", "Notes (1).txt"),
            ("../../etc/passwd", "passwd"),
            (r"C:\Users\sam\log.txt", "log.txt"),
            ("a:b?.txt", "a_b_.txt"),
            (".env", "env"),
            ("..", "file"),
            ("con.txt", "_con.txt"),
            ("größe.md. ", "größe.md"),
        ] {
            assert_eq!(plain_name(name), plain, "{name}");
        }
        let long = plain_name(&format!("{}.pdf", "ü".repeat(200)));
        assert!(long.len() <= MAX_NAME_BYTES && long.ends_with(".pdf"));
    }

    #[test]
    fn secrets_are_recognized() {
        for path in [
            ".env",
            "a/.env.local",
            "/home/u/.ssh/config",
            "certs/server.PEM",
        ] {
            assert!(is_sensitive(Path::new(path)), "{path}");
        }
        for path in [".env.example", "src/env.rs", "keys.rs", "credentials.rs"] {
            assert!(!is_sensitive(Path::new(path)), "{path}");
        }
    }
}

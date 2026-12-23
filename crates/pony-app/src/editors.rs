//! Opens files in the user's own editor.
//!
//! Editors are started directly, with the file as an argument. The program that the system has for
//! a kind of file is never used, because for a script that would run it.

use std::{
    env,
    ffi::{OsStr, OsString},
    fs,
    path::{Path, PathBuf},
    process::Command,
    thread,
};

use serde::Serialize;

/// How an editor learns what to open.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Style {
    /// `folder --goto file:line`, as in VS Code and what is made from it.
    Goto,
    /// `folder file:line`
    Colon,
    /// `file:line`, without the folder, which would open another window each time.
    ColonOnly,
    /// `--line line file`
    JetBrains,
    /// `-nline file`
    NotepadPlus,
    /// `+line file`
    Vim,
    /// `/Edit file`
    VisualStudio,
    /// Only the file.
    Plain,
}

struct Known {
    id: &'static str,
    name: &'static str,
    style: Style,
    /// How the names of its folder start on Windows, and the program in there.
    folders: &'static [&'static str],
    program: &'static str,
    /// Its command on other systems.
    command: &'static str,
}

const fn known(
    id: &'static str,
    name: &'static str,
    style: Style,
    folders: &'static [&'static str],
    program: &'static str,
    command: &'static str,
) -> Known {
    Known {
        id,
        name,
        style,
        folders,
        program,
        command,
    }
}

/// The first one that is installed is used until the user chooses.
#[rustfmt::skip]
const KNOWN: &[Known] = &[
    known("vscode", "VS Code", Style::Goto, &["Microsoft VS Code"], "Code.exe", "code"),
    known("vscode-insiders", "VS Code Insiders", Style::Goto, &["Microsoft VS Code Insiders"], "Code - Insiders.exe", "code-insiders"),
    known("cursor", "Cursor", Style::Goto, &["cursor"], "Cursor.exe", "cursor"),
    known("windsurf", "Windsurf", Style::Goto, &["Windsurf"], "Windsurf.exe", "windsurf"),
    known("antigravity", "Antigravity", Style::Goto, &["Antigravity"], "Antigravity.exe", "antigravity"),
    known("vscodium", "VSCodium", Style::Goto, &["VSCodium"], "VSCodium.exe", "codium"),
    known("zed", "Zed", Style::Colon, &["Zed"], "Zed.exe", "zed"),
    known("rustrover", "RustRover", Style::JetBrains, &["RustRover"], "bin/rustrover64.exe", "rustrover"),
    known("idea", "IntelliJ IDEA", Style::JetBrains, &["IntelliJ IDEA"], "bin/idea64.exe", "idea"),
    known("pycharm", "PyCharm", Style::JetBrains, &["PyCharm"], "bin/pycharm64.exe", "pycharm"),
    known("webstorm", "WebStorm", Style::JetBrains, &["WebStorm"], "bin/webstorm64.exe", "webstorm"),
    known("rider", "Rider", Style::JetBrains, &["Rider", "JetBrains Rider"], "bin/rider64.exe", "rider"),
    known("clion", "CLion", Style::JetBrains, &["CLion"], "bin/clion64.exe", "clion"),
    known("goland", "GoLand", Style::JetBrains, &["GoLand"], "bin/goland64.exe", "goland"),
    known("phpstorm", "PhpStorm", Style::JetBrains, &["PhpStorm"], "bin/phpstorm64.exe", "phpstorm"),
    known("sublime", "Sublime Text", Style::ColonOnly, &["Sublime Text"], "sublime_text.exe", "subl"),
    known("notepad++", "Notepad++", Style::NotepadPlus, &["Notepad++"], "notepad++.exe", ""),
    known("visual-studio", "Visual Studio", Style::VisualStudio, &["Community", "Professional", "Enterprise"], "Common7/IDE/devenv.exe", ""),
    known("notepad", "Notepad", Style::Plain, &["System32"], "notepad.exe", ""),
    known("gnome-text-editor", "Text Editor", Style::Plain, &[], "", "gnome-text-editor"),
    known("kate", "Kate", Style::Plain, &[], "", "kate"),
];

/// An editor on this computer.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Editor {
    pub id: String,
    pub name: String,
    #[serde(skip)]
    program: PathBuf,
    #[serde(skip)]
    style: Style,
}

/// Where programs are.
struct Places {
    windows: bool,
    /// Folders that have a folder for each program, on Windows.
    programs: Vec<PathBuf>,
    /// The folders of `PATH`.
    path: Vec<PathBuf>,
}

impl Places {
    fn here() -> Self {
        let mut path: Vec<_> = env::var_os("PATH")
            .map(|path| env::split_paths(&path).collect())
            .unwrap_or_default();
        if cfg!(target_os = "macos") {
            // An app does not get the path of the terminal.
            path.extend(
                [
                    "/opt/homebrew/bin",
                    "/usr/local/bin",
                    "/Applications/Visual Studio Code.app/Contents/Resources/app/bin",
                    "/Applications/Cursor.app/Contents/Resources/app/bin",
                    "/Applications/Sublime Text.app/Contents/SharedSupport/bin",
                ]
                .map(PathBuf::from),
            );
        }
        let folder = |name| env::var_os(name).map(PathBuf::from);
        let mut programs = Vec::new();
        if cfg!(windows) {
            programs.extend(folder("LOCALAPPDATA").map(|local| local.join("Programs")));
            for root in ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"] {
                let Some(root) = folder(root) else { continue };
                programs.push(root.join("JetBrains"));
                // It has a folder for each version, with one for each edition.
                programs.extend(folders(&root.join("Microsoft Visual Studio")));
                programs.push(root);
            }
            programs.extend(folder("SystemRoot"));
        }
        Places {
            windows: cfg!(windows),
            programs,
            path,
        }
    }

    fn find(&self, known: &Known) -> Option<PathBuf> {
        let path = self.path.iter().filter(|folder| folder.is_absolute());
        if !self.windows {
            let mut programs = path.map(|folder| folder.join(known.command));
            return programs.find(|program| !known.command.is_empty() && program.is_file());
        }
        if known.program.is_empty() {
            return None;
        }
        let is_own = |folder: &PathBuf| {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            let name = name.to_lowercase();
            let mut starts = known.folders.iter();
            starts.any(|start| name.starts_with(&start.to_lowercase()))
        };
        let own = self.programs.iter().flat_map(|root| folders(root));
        let own = own.filter(is_own);
        // Many put their `bin` into the path, with a script. The program is above it, and takes
        // any file name as it is. Shims may lead to such a script.
        let path = path.filter(|folder| folder.file_name() != Some(OsStr::new("shims")));
        let path = path.flat_map(|folder| [folder.parent(), Some(folder)]);
        let mut programs = own
            .chain(path.flatten().map(Path::to_path_buf))
            .map(|folder| folder.join(known.program));
        programs.find(|program| program.is_file())
    }

    fn editors(&self) -> Vec<Editor> {
        let editor = |known: &Known| {
            Some(Editor {
                id: known.id.into(),
                name: known.name.into(),
                program: self.find(known)?,
                style: known.style,
            })
        };
        KNOWN.iter().filter_map(editor).collect()
    }
}

/// The folders in a folder. Newer versions come first.
fn folders(root: &Path) -> Vec<PathBuf> {
    let entries = fs::read_dir(root).into_iter().flatten().flatten();
    let mut folders: Vec<_> = entries
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    folders.sort();
    folders.reverse();
    folders
}

/// The editors that were found on this computer.
pub fn installed() -> Vec<Editor> {
    Places::here().editors()
}

/// A program that the user has chosen.
fn chosen(program: &Path) -> Result<Editor, String> {
    if !program.is_absolute() || !program.is_file() {
        return Err(format!("There is no program {}.", program.display()));
    }
    let stem = program.file_stem().unwrap_or_default().to_string_lossy();
    let same = |known: &&Known| {
        let own = Path::new(known.program).file_stem().unwrap_or_default();
        own.eq_ignore_ascii_case(&*stem) || known.command.eq_ignore_ascii_case(&stem)
    };
    let style = match KNOWN.iter().find(same) {
        Some(known) => known.style,
        None if ["vim", "nvim", "gvim"].contains(&stem.to_lowercase().as_str()) => Style::Vim,
        None => Style::Plain,
    };
    Ok(Editor {
        id: program.to_string_lossy().into_owned(),
        name: stem.into_owned(),
        program: program.into(),
        style,
    })
}

fn arguments(style: Style, folder: &Path, file: &Path, line: Option<u32>) -> Vec<OsString> {
    let with_line = || {
        let mut text = file.as_os_str().to_owned();
        if let Some(line) = line {
            text.push(format!(":{line}"));
        }
        text
    };
    let numbered = |start: &str| line.map(|line| OsString::from(format!("{start}{line}")));
    let (folder, file) = (OsString::from(folder), OsString::from(file));
    match style {
        Style::Goto => vec![folder, "--goto".into(), with_line()],
        Style::Colon => vec![folder, with_line()],
        Style::ColonOnly => vec![with_line()],
        Style::JetBrains => match line {
            Some(line) => vec!["--line".into(), line.to_string().into(), file],
            None => vec![file],
        },
        Style::NotepadPlus => numbered("-n").into_iter().chain([file]).collect(),
        Style::Vim => numbered("+").into_iter().chain([file]).collect(),
        Style::VisualStudio => vec!["/Edit".into(), file],
        Style::Plain => vec![file],
    }
}

/// Opens a file of a project. `editor` is the identifier of one that is installed, or the path of
/// any program.
pub fn open(editor: &str, folder: &Path, file: &Path, line: Option<u32>) -> Result<(), String> {
    if !file.is_file() {
        return Err(format!("There is no file {}.", file.display()));
    }
    let editor = match KNOWN.iter().find(|known| known.id == editor) {
        Some(known) => installed()
            .into_iter()
            .find(|found| found.id == editor)
            .ok_or_else(|| format!("{} is not installed any more.", known.name))?,
        None => chosen(Path::new(editor))?,
    };
    let mut command = Command::new(&editor.program);
    command.args(arguments(editor.style, folder, file, line));
    // As long as it runs, nobody can delete the folder it was started in.
    if let Some(own) = editor.program.parent() {
        command.current_dir(own);
    }
    // With this, an editor made with Electron would not open a window.
    command.env_remove("ELECTRON_RUN_AS_NODE");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // For an editor in the terminal. The others ignore it.
        const CREATE_NEW_CONSOLE: u32 = 0x10;
        command.creation_flags(CREATE_NEW_CONSOLE);
    }
    #[cfg(not(windows))]
    {
        use std::process::Stdio;
        command.stdin(Stdio::null());
        command.stdout(Stdio::null()).stderr(Stdio::null());
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("Cannot start {}: {error}", editor.name))?;
    // It would stay in the list of processes otherwise.
    thread::spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(root: &Path, files: &[&str]) {
        for file in files {
            let file = root.join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, "").unwrap();
        }
    }

    #[test]
    fn editors_are_found_on_windows() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        place(
            root,
            &[
                "Programs/Microsoft VS Code Insiders/Code - Insiders.exe",
                "Programs/cursor/Cursor.exe",
                "JetBrains/PyCharm Community Edition 2025.3/bin/pycharm64.exe",
                "JetBrains/PyCharm 2026.1/readme.txt",
                "elsewhere/code/Code.exe",
                "elsewhere/code/bin/code.cmd",
                "shims/sublime_text.exe",
                "System32/notepad.exe",
            ],
        );
        let places = Places {
            windows: true,
            programs: vec![root.join("Programs"), root.join("JetBrains"), root.into()],
            path: vec![root.join("elsewhere/code/bin"), root.join("shims")],
        };
        let editors = places.editors();
        let ids: Vec<_> = editors.iter().map(|editor| editor.id.as_str()).collect();
        let expected = ["vscode", "vscode-insiders", "cursor", "pycharm", "notepad"];
        assert_eq!(ids, expected);
        // Not the script, which would read parts of a file name as commands.
        assert_eq!(editors[0].program, root.join("elsewhere/code/Code.exe"));
    }

    #[test]
    fn editors_are_found_in_the_path_elsewhere() {
        let folder = tempfile::tempdir().unwrap();
        place(folder.path(), &["zed", "notepad.exe"]);
        let places = Places {
            windows: false,
            programs: Vec::new(),
            path: vec![PathBuf::new(), folder.path().into()],
        };
        let editors = places.editors();
        assert_eq!(editors.len(), 1);
        assert_eq!(editors[0].name, "Zed");
    }

    #[test]
    fn each_editor_gets_the_line_in_its_own_way() {
        let of = |style, line| {
            let all = arguments(style, Path::new("/p"), Path::new("/p/a b.rs"), line);
            let all = all.iter().map(|one| one.to_str().unwrap().to_owned());
            all.collect::<Vec<_>>()
        };
        assert_eq!(of(Style::Goto, Some(7)), ["/p", "--goto", "/p/a b.rs:7"]);
        assert_eq!(of(Style::Goto, None), ["/p", "--goto", "/p/a b.rs"]);
        assert_eq!(of(Style::Colon, Some(7)), ["/p", "/p/a b.rs:7"]);
        assert_eq!(of(Style::ColonOnly, Some(7)), ["/p/a b.rs:7"]);
        let line = of(Style::JetBrains, Some(7));
        assert_eq!(line, ["--line", "7", "/p/a b.rs"]);
        assert_eq!(of(Style::NotepadPlus, Some(7)), ["-n7", "/p/a b.rs"]);
        assert_eq!(of(Style::Vim, None), ["/p/a b.rs"]);
        assert_eq!(of(Style::VisualStudio, Some(7)), ["/Edit", "/p/a b.rs"]);
        assert_eq!(of(Style::Plain, Some(7)), ["/p/a b.rs"]);
    }

    #[test]
    fn a_chosen_program_is_recognized() {
        let folder = tempfile::tempdir().unwrap();
        place(folder.path(), &["Code.exe", "nvim.exe", "mine.exe"]);
        let style = |name: &str| chosen(&folder.path().join(name)).unwrap().style;
        assert_eq!(style("Code.exe"), Style::Goto);
        assert_eq!(style("nvim.exe"), Style::Vim);
        assert_eq!(style("mine.exe"), Style::Plain);
        assert!(chosen(&folder.path().join("missing.exe")).is_err());
        assert!(chosen(Path::new("mine.exe")).is_err());
    }
}

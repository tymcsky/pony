//! Files that Pony keeps in the project for the model, where its tools and its commands can read them
//! without asking. Git does not see them, and neither does an undo.

use std::{
    fs,
    io::{self, Write},
    path::Path,
    time::{Duration, SystemTime},
};

use pony_protocol::new_id;

use crate::{ToolContext, clip, clip_with, errors_in::errors_in, middle, paths};

const OUTPUT_FOLDER: &str = ".pony/output";
/// After this time a file is removed when something new is kept.
const KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// Which part of the room can go to errors from the middle of an output.
const ERRORS_SHARE: usize = 3;
/// How long the names of the folders for single files are.
const ID_LENGTH: usize = 8;

/// Puts a file into `folder` of the project and returns its path there. The error says why that did not
/// work.
pub fn keep(root: &Path, folder: &str, name: &str, bytes: &[u8]) -> Result<String, String> {
    let text = |error: io::Error| error.to_string();
    let path = root.join(folder);
    fs::create_dir_all(&path).map_err(text)?;
    // A project from somewhere else could have a link here that leads out of it.
    if paths::canonical(&path).map_err(text)? != path {
        return Err(format!("{folder} leads to another folder"));
    }
    write_new(&path.join(".gitignore"), b"*\n").or_else(|error| match error.kind() {
        io::ErrorKind::AlreadyExists => Ok(()),
        _ => Err(text(error)),
    })?;
    remove_old(&path);
    let id = new_id();
    let id = &id[id.len() - ID_LENGTH..];
    let name = paths::plain_name(name);
    fs::create_dir(path.join(id)).map_err(text)?;
    write_new(&path.join(id).join(&name), bytes).map_err(text)?;
    Ok(format!("{folder}/{id}/{name}"))
}

/// Shortens what a program printed. If something is left out, the whole text goes into a file, so that
/// the model can look there instead of running the program again, and it sees what looks like an error.
pub fn clip_and_keep(context: &ToolContext, text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.into();
    }
    match keep(&context.root, OUTPUT_FOLDER, "output.txt", text.as_bytes()) {
        Ok(path) => {
            let room = max / ERRORS_SHARE;
            let errors = errors_in(text, middle(text, max - room), room);
            let mut remark = format!(
                ". The whole output is in {path}. Search it with grep, or read a part of it with \
                 read_file, instead of running this again."
            );
            if let Some(errors) = &errors {
                remark.push_str(&format!(
                    " These lines in the part that is left out look like errors:\n{errors}"
                ));
            }
            let max = max - errors.map_or(0, |errors| errors.len().min(room));
            clip_with(text, max, &remark)
        }
        // The shortened text is what the model would get anyway.
        Err(_) => clip(text, max),
    }
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut options = fs::OpenOptions::new();
    let mut file = options.write(true).create_new(true).open(path)?;
    file.write_all(bytes)
}

/// Removes files from long ago. Nothing depends on this, so errors do not matter.
fn remove_old(folder: &Path) {
    let Some(oldest) = SystemTime::now().checked_sub(KEPT) else {
        return;
    };
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let is_own = name.len() == ID_LENGTH && name.chars().all(|c| c.is_ascii_hexdigit());
        // This does not follow links.
        let is_old = entry.metadata().is_ok_and(|meta| {
            meta.is_dir() && meta.modified().is_ok_and(|modified| modified < oldest)
        });
        if is_own && is_old {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    const FOLDER: &str = ".pony/attachments";

    #[test]
    fn long_output_can_be_read_in_full() {
        let project = Project::new(&[]);
        let text: String = (0..500).map(|n| format!("line {n}\n")).collect();
        let short = clip_and_keep(&project.context, &text, 1_000);
        assert!(short.starts_with("line 0\n") && short.ends_with("line 499\n"));
        assert!(!short.contains("line 200\n"));
        let path = short.split("output is in ").nth(1).unwrap();
        let path = path.split(". Search").next().unwrap();
        assert_eq!(project.text(path), text);
        assert_eq!(project.text(".pony/output/.gitignore"), "*\n");

        assert_eq!(clip_and_keep(&project.context, "short", 1_000), "short");
        let files = fs::read_dir(project.context.root.join(OUTPUT_FOLDER)).unwrap();
        assert_eq!(files.count(), 2);
    }

    #[test]
    fn an_error_in_the_middle_is_shown() {
        let project = Project::new(&[]);
        let mut lines: Vec<_> = (1..=500).map(|n| format!("test {n} ... ok")).collect();
        lines[249] = "error: it broke".into();
        let short = clip_and_keep(&project.context, &lines.join("\n"), 1_000);
        assert!(
            short.contains("look like errors:\n250\terror: it broke\n"),
            "{short}"
        );
        assert!(short.len() < 1_500, "{}", short.len());
    }

    #[test]
    fn files_from_long_ago_are_removed() {
        let project = Project::new(&[]);
        let root = &project.context.root;
        let old = keep(root, FOLDER, "a.txt", b"one").unwrap();
        let folder = root.join(&old);
        let folder = folder.parent().unwrap();
        let other = root.join(FOLDER).join("mine");
        fs::create_dir(&other).unwrap();
        let recent = keep(root, FOLDER, "b.txt", b"two").unwrap();
        assert!(folder.exists());
        #[cfg(unix)]
        {
            let long_ago = SystemTime::now() - 2 * KEPT;
            for folder in [folder, &other] {
                let opened = fs::File::open(folder).unwrap();
                opened.set_modified(long_ago).unwrap();
            }
            keep(root, FOLDER, "c.txt", b"three").unwrap();
            assert!(!folder.exists() && other.exists());
        }
        assert!(root.join(&recent).exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_out_of_the_project_is_not_followed() {
        let project = Project::new(&[]);
        let root = &project.context.root;
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.join(".pony")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.join(FOLDER)).unwrap();
        assert!(keep(root, FOLDER, "a.txt", b"one").is_err());
        assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
    }
}

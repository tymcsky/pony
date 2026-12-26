//! Remembers from one chat to the next that a model writes its calls as text. Each new chat would else lose a few
//! replies until Pony knows it, and offering another tool in the middle makes the server read all of it again.

use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};

/// Another model can get the same name later, so this is found out anew from time to time.
const KEPT: Duration = Duration::from_secs(7 * 24 * 60 * 60);

fn file(home: &Path, model: &str) -> PathBuf {
    let safe = |c: char| if c.is_ascii_alphanumeric() { c } else { '-' };
    let name: String = model.chars().map(safe).take(100).collect();
    home.join("habits").join(format!("{name}.txt"))
}

pub fn writes_calls_as_text(home: &Path, model: &str) -> bool {
    let changed = fs::metadata(file(home, model)).and_then(|file| file.modified());
    // A time in the future has no age.
    changed.is_ok_and(|changed| changed.elapsed().unwrap_or_default() < KEPT)
}

pub fn note_calls_as_text(home: &Path, model: &str) {
    let file = file(home, model);
    let text = "This model often writes its calls as text, so Pony asks for each reply as a call. Delete this file \
                to have it tried anew.\n";
    let write = || {
        fs::create_dir_all(file.parent().unwrap_or(home))?;
        fs::write(&file, text)
    };
    // The next chat then finds it out by itself.
    let _: std::io::Result<()> = write();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_habit_is_kept_for_one_model_and_not_for_ever() {
        let home = tempfile::tempdir().unwrap();
        note_calls_as_text(home.path(), "org/small:8b");
        assert!(writes_calls_as_text(home.path(), "org/small:8b"));
        assert!(!writes_calls_as_text(home.path(), "org/other"));
        let file = fs::File::options()
            .write(true)
            .open(file(home.path(), "org/small:8b"))
            .unwrap();
        file.set_modified(std::time::SystemTime::now() - KEPT)
            .unwrap();
        assert!(!writes_calls_as_text(home.path(), "org/small:8b"));
    }
}

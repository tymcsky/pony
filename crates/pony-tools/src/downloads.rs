//! Finds files that a command wanted to download, but that hold the site's error page instead. curl
//! saves such a page and says nothing. For GitHub, it also adds the files that there really are.

use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use crate::{
    Running, ToolContext, github,
    outcome::Outcome,
    paths,
    shell::{end_line, temp_variable, tools_variable},
};

/// Enough of a file to see what it is.
const MAX_START: u64 = 4096;
/// An error in plain text is not longer than this.
const MAX_ERROR_BYTES: usize = 200;
const MAX_WORDS: usize = 200;
/// Some file systems only know when a file changed to the nearest two seconds.
const CLOCK_ERROR: Duration = Duration::from_secs(2);

/// Files that never start like a page.
const BINARY: [&str; 25] = [
    "zip", "exe", "msi", "gz", "tgz", "xz", "txz", "bz2", "zst", "7z", "rar", "tar", "dmg", "pkg",
    "deb", "rpm", "apk", "appimage", "jar", "whl", "pdf", "png", "jpg", "ttf", "wasm",
];

/// The words of a script, without quotes and other signs around them.
pub(crate) fn words(script: &str) -> impl Iterator<Item = &str> {
    let is_sign = |c: char| c.is_whitespace() || "'\"`;|<>,()=".contains(c);
    script.split(is_sign).filter(|word| !word.is_empty())
}

/// What a command may download, and since when.
pub(crate) struct Downloads {
    script: String,
    root: PathBuf,
    temp: PathBuf,
    tools: Option<PathBuf>,
    started: SystemTime,
}

impl Downloads {
    /// `None` if the command names no address. This has to be called before it runs.
    pub fn of(script: &str, context: &ToolContext) -> Option<Self> {
        let script = script.to_owned();
        (script.contains("http://") || script.contains("https://")).then(|| Downloads {
            script,
            root: context.root.clone(),
            temp: match &context.sandbox {
                Some(sandbox) => sandbox.temp().into(),
                None => std::env::temp_dir(),
            },
            tools: context.tools.clone(),
            started: SystemTime::now(),
        })
    }

    /// Adds what is wrong with the downloads to how the command ended.
    pub async fn check(
        &self,
        outcome: Outcome,
        outside: bool,
        context: &ToolContext,
        running: &Running,
    ) -> Outcome {
        let problem = self.problem();
        let is_missing = problem.is_some();
        let mut text = outcome.text;
        let look_up = github::after_command(&self.script, &text, is_missing, outside, context);
        let files = tokio::select! {
            () = running.cancel.cancelled() => None,
            files = look_up => files,
        };
        if let Some(problem) = problem {
            end_line(&mut text);
            text.push_str(&format!("[But {problem}]"));
        } else if let Some(advice) = self.advice(context) {
            end_line(&mut text);
            text.push_str(&advice);
        }
        if let Some(files) = files {
            end_line(&mut text);
            text.push_str(&format!("[Pony looked it up:\n{files}]"));
        }
        Outcome {
            text,
            is_error: outcome.is_error || is_missing,
        }
    }

    /// Says which of the saved files are error pages, for the model.
    pub fn problem(&self) -> Option<String> {
        let files = self.error_pages();
        if files.is_empty() {
            return None;
        }
        let names: Vec<_> = files
            .iter()
            .map(|path| paths::display(&self.root, path))
            .collect();
        Some(format!(
            "the download failed: the site sent an error page, and that is all that is in {}. The \
             internet works, but the address is wrong or needs a sign-in. Delete what was saved, \
             and look up the right address instead of guessing another one.",
            names.join(", ")
        ))
    }

    fn error_pages(&self) -> BTreeSet<PathBuf> {
        let names = self.names();
        let mut folders = vec![self.root.clone(), self.temp.clone()];
        folders.extend(self.tools.clone());
        // The command may have changed to one of the folders that it names.
        let named = names.iter().map(|name| self.root.join(name));
        folders.extend(named.filter(|path| path.is_dir()));
        let files = folders
            .iter()
            .flat_map(|folder| names.iter().map(|name| folder.join(name)));
        files
            .filter(|path| self.is_new(path) && is_error_page(path))
            .filter_map(|path| paths::canonical(&path).ok())
            .collect()
    }

    /// The names that the files of the command may have.
    fn names(&self) -> Vec<&str> {
        let words = words(&self.script).take(MAX_WORDS);
        words.map(file_name).collect()
    }

    /// Says how to keep a program or an archive that would go away with the session.
    fn advice(&self, context: &ToolContext) -> Option<String> {
        // Without a sandbox, the temporary folder is the one of the system, which stays.
        context.sandbox.as_ref()?;
        self.tools.as_ref()?;
        let name = self.saved_in_temp()?;
        let kind = context.shell.kind;
        let (temp, tools) = (temp_variable(kind), tools_variable(kind));
        Some(format!(
            "[{temp} is deleted when this session is closed. If {name} is a tool, move it to {tools} \
             and unpack it there, so that later sessions have it too.]"
        ))
    }

    /// A new program or archive in the temporary folder.
    fn saved_in_temp(&self) -> Option<&str> {
        let is_saved = |name: &&str| {
            let path = self.temp.join(name);
            // The name can also be a whole path to somewhere else.
            path.starts_with(&self.temp) && is_binary(&path) && self.is_new(&path)
        };
        self.names().into_iter().find(is_saved)
    }

    fn is_new(&self, path: &Path) -> bool {
        let changed = fs::metadata(path).ok().filter(fs::Metadata::is_file);
        let changed = changed.and_then(|meta| meta.modified().ok());
        changed.is_some_and(|changed| changed + CLOCK_ERROR >= self.started)
    }
}

/// The file that a word of a script stands for. For an address, that is the name curl -O gives it,
/// and for `$TMPDIR/a.zip`, it is what comes after the variable.
fn file_name(word: &str) -> &str {
    if word.contains("://") {
        let path = word.split(['?', '#']).next().unwrap_or_default();
        return path.rsplit('/').next().unwrap_or_default();
    }
    match word.split_once(['/', '\\']) {
        Some((variable, rest)) if variable.starts_with('$') => rest,
        _ => word,
    }
}

fn is_error_page(path: &Path) -> bool {
    let mut start = Vec::new();
    // A file that cannot be read is not known to be wrong.
    let read = File::open(path).and_then(|file| file.take(MAX_START).read_to_end(&mut start));
    if read.is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&start).to_lowercase();
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.len() <= MAX_ERROR_BYTES && says_not_found(text) {
        return true;
    }
    if is_binary(path) {
        // A page, or an error in XML or JSON.
        return text.starts_with(['<', '{']);
    }
    let title = text.split_once("<title>");
    let title = title.and_then(|(_, rest)| rest.split_once("</title>"));
    title.is_some_and(|(title, _)| says_not_found(title.trim()))
}

fn is_binary(path: &Path) -> bool {
    let extension = path.extension().and_then(OsStr::to_str).unwrap_or_default();
    BINARY.contains(&extension.to_lowercase().as_str())
}

fn says_not_found(text: &str) -> bool {
    let text = text.strip_prefix("404").unwrap_or(text);
    let text = text.trim_start_matches([':', '-', ' ', '.']);
    text.starts_with("not found") || text.starts_with("page not found")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    fn problem(script: &str, files: &[(&str, &str)]) -> Option<String> {
        let project = Project::new(&[]);
        let downloads = Downloads::of(script, &project.context)?;
        for (name, text) in files {
            let path = project.dir.path().join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        }
        downloads.problem()
    }

    #[test]
    fn an_error_page_is_not_a_download() {
        let page = "<!DOCTYPE html><title>Page not found</title>";
        for (script, name, text) in [
            ("curl -L -o a.zip https://x.org/b.zip", "a.zip", "Not Found"),
            ("curl -LO 'https://x.org/b.zip?c=d'", "b.zip", "Not Found\n"),
            ("curl --output=a https://x.org/b", "a", "404: Not Found"),
            (
                "mkdir -p tools; cd tools && curl -O https://x.org/b.tar.gz",
                "tools/b.tar.gz",
                "<?xml version=\"1.0\"?><Error/>",
            ),
            (
                "$out = \"tools/a.zip\"; curl.exe -o $out https://x.org/b",
                "tools/a.zip",
                page,
            ),
            ("wget -O a.html https://x.org/b", "a.html", page),
        ] {
            let problem = problem(script, &[(name, text)]);
            let problem = problem.unwrap_or_else(|| panic!("{script}"));
            assert!(problem.contains(name), "{problem}");
        }
    }

    #[test]
    fn other_files_are_left_alone() {
        let page = "<!DOCTYPE html><title>Docs</title>Not found here";
        for (script, name, text) in [
            ("curl -o a.zip https://x.org/b.zip", "a.zip", "PK\u{3}\u{4}"),
            ("curl -o a.html https://x.org", "a.html", page),
            ("curl -o a.json https://x.org", "a.json", "{\"a\": 1}"),
            ("curl -o a.zip https://x.org/b.zip", "c.zip", "Not Found"),
            ("echo Not Found > a.txt", "a.txt", "Not Found"),
        ] {
            assert_eq!(problem(script, &[(name, text)]), None, "{script}");
        }
    }

    #[test]
    fn a_tool_in_the_temporary_folder_is_noticed() {
        let project = Project::new(&[]);
        let temp = project.dir.path().join("temp");
        fs::create_dir(&temp).unwrap();
        for (script, is_noticed) in [
            ("curl -o $env:TEMP\\a.zip https://x.org/b.zip", true),
            ("curl -o $TMPDIR/a.zip https://x.org/b.zip", true),
            ("curl -o $TMPDIR/a.json https://x.org/a", false),
            ("curl -o $PONY_TOOLS/c.zip https://x.org/a", false),
        ] {
            let mut downloads = Downloads::of(script, &project.context).unwrap();
            downloads.temp = temp.clone();
            for name in ["a.zip", "a.json"] {
                fs::write(temp.join(name), "PK").unwrap();
            }
            let found = downloads.saved_in_temp();
            assert_eq!(found, is_noticed.then_some("a.zip"), "{script}");
        }
    }

    #[test]
    fn an_older_file_is_not_from_this_command() {
        let project = Project::new(&[("a.zip", "Not Found")]);
        let script = "curl https://x.org; ls a.zip";
        let mut downloads = Downloads::of(script, &project.context).unwrap();
        assert!(downloads.problem().is_some());
        downloads.started += Duration::from_secs(60);
        assert_eq!(downloads.problem(), None);
    }
}

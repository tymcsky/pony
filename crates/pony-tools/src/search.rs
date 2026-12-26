use std::{
    fmt::Write,
    path::{Path, PathBuf},
    time::SystemTime,
};

use async_trait::async_trait;
use globset::{GlobBuilder, GlobMatcher};
use grep_regex::{RegexMatcher, RegexMatcherBuilder};
use grep_searcher::{BinaryDetection, Searcher, SearcherBuilder, Sink, SinkContext, SinkMatch};
use ignore::WalkBuilder;
use pony_protocol::model::ToolSpec;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, parse, paths};

const MAX_FILES: usize = 200;
const MAX_OUTPUT_BYTES: usize = 40_000;
const MAX_LINE_CHARS: usize = 400;

pub struct Glob;
pub struct Grep;

#[derive(Deserialize)]
struct GlobInput {
    /// The model has to say it, but one that leaves it out means all files.
    #[serde(default = "all_files")]
    pattern: String,
    #[serde(default)]
    path: Option<String>,
}

fn all_files() -> String {
    "*".into()
}

#[derive(Deserialize)]
struct GrepInput {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    glob: Option<String>,
    #[serde(default)]
    ignore_case: bool,
    #[serde(default)]
    context: usize,
    #[serde(default)]
    files_only: bool,
}

struct FindFiles {
    base: PathBuf,
    glob: GlobMatcher,
}

struct SearchFiles {
    base: PathBuf,
    matcher: RegexMatcher,
    glob: Option<GlobMatcher>,
    context: usize,
    files_only: bool,
}

impl Tool for Glob {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "glob".into(),
            description: format!(
                "Finds files by name, such as `src/**/*.rs`, most recently changed first. Hidden \
                 files and files that Git ignores are left out. At most {MAX_FILES} are returned."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string", "description": "A pattern without a slash matches names in every folder"},
                    "path": {"type": "string", "description": "The folder to search. Default: the project folder"},
                },
                "required": ["pattern"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: GlobInput = parse(input)?;
        let base = paths::resolve(&context.root, input.path.as_deref().unwrap_or("."))?;
        Ok(Prepared {
            access: Access::Read(base.clone()),
            title: title("Find files", &input.pattern, input.path.as_deref()),
            diff: None,
            action: Box::new(FindFiles {
                glob: matcher(&input.pattern)?,
                base,
            }),
        })
    }
}

impl Tool for Grep {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "grep".into(),
            description: "Searches file contents with a regular expression (Rust syntax). Hidden \
                 files, binary files and files that Git ignores are left out, unless `path` names \
                 one of them. To find where something is used, start with files_only."
                .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "pattern": {"type": "string"},
                    "path": {"type": "string", "description": "A file or folder. Default: the project folder"},
                    "glob": {"type": "string", "description": "Only search files that match, such as `*.rs`"},
                    "ignore_case": {"type": "boolean"},
                    "context": {"type": "integer", "minimum": 0, "maximum": 20, "description": "Lines to show around each match"},
                    "files_only": {"type": "boolean", "description": "Only list the files that match"},
                },
                "required": ["pattern"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: GrepInput = parse(input)?;
        let base = paths::resolve(&context.root, input.path.as_deref().unwrap_or("."))?;
        let regex = RegexMatcherBuilder::new()
            .case_insensitive(input.ignore_case)
            .build(&input.pattern)
            .map_err(|error| format!("Invalid pattern: {error}"))?;
        Ok(Prepared {
            access: Access::Read(base.clone()),
            title: title("Search", &input.pattern, input.path.as_deref()),
            diff: None,
            action: Box::new(SearchFiles {
                base,
                matcher: regex,
                glob: input.glob.as_deref().map(matcher).transpose()?,
                context: input.context.min(20),
                files_only: input.files_only,
            }),
        })
    }
}

fn title(verb: &str, pattern: &str, path: Option<&str>) -> String {
    match path {
        Some(path) => format!("{verb} {pattern} in {path}"),
        None => format!("{verb} {pattern}"),
    }
}

fn matcher(pattern: &str) -> Result<GlobMatcher, String> {
    // The names that it is compared with do not start like this.
    let pattern = pattern.strip_prefix("./").unwrap_or(pattern);
    let pattern = match pattern.contains('/') {
        true => pattern.to_owned(),
        false => format!("**/{pattern}"),
    };
    GlobBuilder::new(&pattern)
        .literal_separator(true)
        .build()
        .map(|glob| glob.compile_matcher())
        .map_err(|error| format!("Invalid glob: {error}"))
}

/// The files below `base`. Links are not followed, so a walk stays inside the folder that the
/// permission gate allowed.
pub(crate) fn walk(base: &Path) -> impl Iterator<Item = PathBuf> {
    WalkBuilder::new(base)
        .require_git(false)
        .sort_by_file_path(Path::cmp)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(ignore::DirEntry::into_path)
}

/// Runs a search on a thread of its own, because walking a large project takes a while.
async fn blocking<F>(work: F) -> ToolOutput
where
    F: FnOnce() -> ToolOutput + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .unwrap_or_else(|error| ToolOutput::error(format!("The search failed: {error}")))
}

#[async_trait]
impl Action for FindFiles {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        let root = context.root.clone();
        blocking(move || self.find(&root, &running.cancel)).await
    }
}

impl FindFiles {
    fn find(&self, root: &Path, cancel: &CancellationToken) -> ToolOutput {
        if !self.base.is_dir() {
            return ToolOutput::error(format!(
                "There is no folder {}. Use glob without a path to see the project's files.",
                paths::display(root, &self.base)
            ));
        }
        let mut found: Vec<(SystemTime, PathBuf)> = walk(&self.base)
            .take_while(|_| !cancel.is_cancelled())
            .filter(|path| {
                let relative = path.strip_prefix(&self.base).unwrap_or(path);
                self.glob.is_match(relative)
            })
            .map(|path| {
                let changed = path.metadata().and_then(|meta| meta.modified());
                (changed.unwrap_or(SystemTime::UNIX_EPOCH), path)
            })
            .collect();
        if found.is_empty() {
            return ToolOutput::ok("No files match.");
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        let mut text = String::new();
        for (_, path) in found.iter().take(MAX_FILES) {
            writeln!(text, "{}", paths::display(root, path)).unwrap();
        }
        if found.len() > MAX_FILES {
            writeln!(text, "[{} more files]", found.len() - MAX_FILES).unwrap();
        }
        ToolOutput::ok(text)
    }
}

#[async_trait]
impl Action for SearchFiles {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        let root = context.root.clone();
        let max = context.result_limit(MAX_OUTPUT_BYTES);
        blocking(move || self.search(&root, max, &running.cancel)).await
    }
}

impl SearchFiles {
    fn search(&self, root: &Path, max: usize, cancel: &CancellationToken) -> ToolOutput {
        let single = self.base.is_file();
        let files: Box<dyn Iterator<Item = PathBuf>> = match single {
            true => Box::new(std::iter::once(self.base.clone())),
            false if self.base.is_dir() => Box::new(walk(&self.base)),
            false => {
                return ToolOutput::error(format!(
                    "{} does not exist. Use glob to find it.",
                    paths::display(root, &self.base)
                ));
            }
        };
        let mut searcher = SearcherBuilder::new()
            .binary_detection(BinaryDetection::quit(0))
            .before_context(self.context)
            .after_context(self.context)
            .build();
        let mut output = String::new();
        for path in files {
            if cancel.is_cancelled() || output.len() > max {
                break;
            }
            let relative = path.strip_prefix(&self.base).unwrap_or(&path);
            let wanted = self
                .glob
                .as_ref()
                .is_none_or(|glob| glob.is_match(relative));
            // Files with secrets need a permission of their own.
            if !single && (!wanted || paths::is_sensitive(&path)) {
                continue;
            }
            let mut hits = Hits {
                name: paths::display(root, &path),
                files_only: self.files_only,
                found: false,
                max,
                output: &mut output,
            };
            // A file that cannot be read is skipped, as other search tools do.
            let _ = searcher.search_path(&self.matcher, &path, &mut hits);
        }
        if output.is_empty() {
            return ToolOutput::ok("No matches.");
        }
        if output.len() > max {
            output.push_str(
                "[There are more matches. Narrow the search with path or glob, or set files_only. To \
                 count or compare them, write a short script and run it.]\n",
            );
        }
        ToolOutput::ok(output)
    }
}

struct Hits<'a> {
    name: String,
    files_only: bool,
    found: bool,
    max: usize,
    output: &'a mut String,
}

impl Hits<'_> {
    fn line(&mut self, number: Option<u64>, mark: char, bytes: &[u8]) -> bool {
        let text = String::from_utf8_lossy(bytes);
        let text = text.trim_end_matches(['\r', '\n']);
        let short: String = text.chars().take(MAX_LINE_CHARS).collect();
        let number = number.unwrap_or(0);
        writeln!(self.output, "{}{mark}{number}{mark}{short}", self.name).unwrap();
        self.output.len() <= self.max
    }
}

impl Sink for Hits<'_> {
    type Error = std::io::Error;

    fn matched(&mut self, _: &Searcher, hit: &SinkMatch<'_>) -> Result<bool, Self::Error> {
        if self.files_only {
            if !self.found {
                writeln!(self.output, "{}", self.name).unwrap();
            }
            self.found = true;
            return Ok(false);
        }
        Ok(self.line(hit.line_number(), ':', hit.bytes()))
    }

    fn context(&mut self, _: &Searcher, near: &SinkContext<'_>) -> Result<bool, Self::Error> {
        if self.files_only {
            return Ok(true);
        }
        Ok(self.line(near.line_number(), '-', near.bytes()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    fn project() -> Project {
        Project::new(&[
            ("src/main.rs", "fn main() {\n    run();\n}\n"),
            ("src/deep/run.rs", "pub fn run() {}\n"),
            ("target/out.rs", "fn run() {}\n"),
            ("server.pem", "run secret\n"),
            (".gitignore", "target\n"),
            ("notes.md", "Run it.\n"),
        ])
    }

    #[tokio::test]
    async fn glob_skips_ignored_files() {
        let output = project().call(&Glob, json!({"pattern": "*.rs"})).await.text;
        let mut lines: Vec<_> = output.lines().collect();
        lines.sort_unstable();
        assert_eq!(lines, ["src/deep/run.rs", "src/main.rs"]);
        let all = project().call(&Glob, json!({"path": "src/deep"})).await;
        assert_eq!(all.text, "src/deep/run.rs\n");
        let output = project().call(&Glob, json!({"pattern": "src/*.rs"})).await;
        assert_eq!(output.text, "src/main.rs\n");
        let output = project()
            .call(&Glob, json!({"pattern": "./src/*.rs"}))
            .await;
        assert_eq!(output.text, "src/main.rs\n");
    }

    #[tokio::test]
    async fn grep_finds_lines_and_leaves_out_secrets() {
        let project = project();
        let output = project.call(&Grep, json!({"pattern": r"run\("})).await.text;
        assert_eq!(
            output,
            "src/deep/run.rs:1:pub fn run() {}\nsrc/main.rs:2:    run();\n"
        );
        let input = json!({"pattern": "RUN", "ignore_case": true, "files_only": true});
        let output = project.call(&Grep, input).await.text;
        assert_eq!(output, "notes.md\nsrc/deep/run.rs\nsrc/main.rs\n");
        let input = json!({"pattern": r"run\(", "glob": "main.rs", "context": 1});
        let output = project.call(&Grep, input).await.text;
        assert_eq!(output.lines().count(), 3);
        assert!(project.call(&Grep, json!({"pattern": "("})).await.is_error);
    }
}

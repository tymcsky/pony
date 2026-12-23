//! Looks up which files a release on GitHub really has, because models make up their names.

use std::{cmp::Reverse, collections::HashSet, fmt::Write, time::Duration};

use reqwest::{StatusCode, Url};
use serde::Deserialize;
use similar::TextDiff;

use crate::{ToolContext, downloads::words, web};

const API: &str = "https://api.github.com";
const HOSTS: [&str; 2] = ["github.com", "api.github.com"];
const MAX_FILES: usize = 40;
/// How many releases of one command are looked up.
const MAX_LOOKUPS: usize = 2;
const TIME_LIMIT: Duration = Duration::from_secs(10);

/// A link to the releases of a project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Link {
    /// `owner/name`
    project: String,
    /// `None` stands for the latest release.
    tag: Option<String>,
    /// The file that the link should load. `None` if it is a page.
    file: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    browser_download_url: String,
}

impl Release {
    /// The names as they are in links.
    fn files(&self) -> Vec<&str> {
        let links = self.assets.iter();
        let links = links.filter_map(|asset| asset.browser_download_url.rsplit_once('/'));
        links.map(|(_, name)| name).collect()
    }
}

impl Link {
    pub fn of(url: &Url) -> Option<Self> {
        if !matches!(url.host_str()?, "github.com" | "www.github.com") {
            return None;
        }
        let parts: Vec<_> = url
            .path_segments()?
            .filter(|part| !part.is_empty())
            .collect();
        let [owner, name, "releases", rest @ ..] = parts.as_slice() else {
            return None;
        };
        let is_name = |text: &str| {
            text.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        };
        if !is_name(owner) || !is_name(name) {
            return None;
        }
        let (tag, file) = match rest {
            [] | ["latest"] => (None, None),
            ["latest", "download", file] => (None, Some(*file)),
            // A tag can have a slash.
            ["tag", tag @ ..] if !tag.is_empty() => (Some(tag.join("/")), None),
            ["download", tag @ .., file] if !tag.is_empty() => (Some(tag.join("/")), Some(*file)),
            _ => return None,
        };
        Some(Link {
            project: format!("{owner}/{name}"),
            tag: tag.filter(|tag| is_plain(tag)),
            file: file.filter(|file| is_plain(file)).map(String::from),
        })
    }

    /// What the project has instead of the file that was not found, for the model. `None` if the
    /// link is right.
    pub async fn look_up(&self) -> Option<String> {
        self.look_up_at(API).await
    }

    async fn look_up_at(&self, api: &str) -> Option<String> {
        let found = tokio::time::timeout(TIME_LIMIT, self.find(api)).await;
        found.unwrap_or_else(|_| Err("GitHub took too long to answer".into())).unwrap_or_else(|why| {
            Some(format!(
                "Pony could not look up the files of {} on GitHub: {why}. Look for the right link on \
                 the project's own site or with a search. Do not guess it.",
                self.project
            ))
        })
    }

    async fn find(&self, api: &str) -> Result<Option<String>, String> {
        let base = format!("{api}/repos/{}/releases", self.project);
        let one = match &self.tag {
            Some(tag) => format!("{base}/tags/{tag}"),
            None => format!("{base}/latest"),
        };
        if let Some(text) = ask(&one).await? {
            return Ok(self.describe(&parse(&text)?));
        }
        let Some(text) = ask(&format!("{base}?per_page=10")).await? else {
            return Ok(Some(format!(
                "GitHub has no public project {}. Search for its right name.",
                self.project
            )));
        };
        let releases: Vec<Release> = parse(&text)?;
        let Some(newest) = releases.first() else {
            return Ok(Some(format!(
                "{} has no releases on GitHub. Look for the download on its own site.",
                self.project
            )));
        };
        let mut text = String::new();
        if let Some(tag) = &self.tag {
            let tags: Vec<_> = releases.iter().map(|r| r.tag_name.as_str()).collect();
            writeln!(
                text,
                "{} has no release {tag} on GitHub. The newest are: {}.",
                self.project,
                tags.join(", ")
            )
            .expect("writing to a string cannot fail");
        }
        text.push_str(&self.list(newest));
        Ok(Some(text))
    }

    /// `None` if the release has the file.
    fn describe(&self, release: &Release) -> Option<String> {
        let Some(file) = &self.file else {
            return Some(self.list(release));
        };
        if release.files().contains(&file.as_str()) {
            return None;
        }
        let list = self.list(release);
        Some(format!("There is no file {file} in this release.\n{list}"))
    }

    /// The files of a release, with the ones first that are most like the one in the link.
    fn list(&self, release: &Release) -> String {
        let (project, tag) = (&self.project, &release.tag_name);
        let mut files = release.files();
        if files.is_empty() {
            return format!("The release {tag} of {project} has no files on GitHub.");
        }
        if let Some(wanted) = &self.file {
            let wanted = wanted.to_lowercase();
            files.sort_by_cached_key(|name| Reverse(likeness(&wanted, &name.to_lowercase())));
        }
        let more = match files.len().saturating_sub(MAX_FILES) {
            0 => String::new(),
            more => format!("\n(and {more} more)"),
        };
        files.truncate(MAX_FILES);
        format!(
            "These are the files of the release {tag} of {project}. Each link is \
             https://github.com/{project}/releases/download/{tag}/ and then the name:\n{}{more}",
            files.join("\n")
        )
    }
}

/// Whether a part of an address has no variables of a script in it, such as `$name`, `{name}` or
/// `%name%`. A brace is escaped by now.
fn is_plain(text: &str) -> bool {
    let is_hex = |part: &str| {
        let letters = part.as_bytes();
        letters.len() >= 2 && letters[..2].iter().all(u8::is_ascii_hexdigit)
    };
    !text.contains(['$', '*']) && !text.contains("%7B") && text.split('%').skip(1).all(is_hex)
}

/// From 0 to 1000.
fn likeness(a: &str, b: &str) -> u32 {
    (TextDiff::from_chars(a, b).ratio() * 1000.0) as u32
}

/// `None` if there is no such thing.
async fn ask(url: &str) -> Result<Option<String>, String> {
    let url = Url::parse(url).map_err(|error| error.to_string())?;
    let (status, text) = web::get(url).await?;
    match status {
        StatusCode::NOT_FOUND => Ok(None),
        _ if status.is_success() => Ok(Some(text)),
        _ => Err(format!("it answered {status}")),
    }
}

fn parse<'a, T: Deserialize<'a>>(text: &'a str) -> Result<T, String> {
    serde_json::from_str(text).map_err(|error| format!("its answer makes no sense: {error}"))
}

/// The links to releases in a script, one for each release.
fn links(script: &str) -> Vec<Link> {
    let mut known = HashSet::new();
    words(script)
        .filter(|word| word.contains("/download/"))
        .filter_map(|word| Link::of(&Url::parse(word).ok()?))
        .filter(|link| known.insert((link.project.clone(), link.tag.clone())))
        .take(MAX_LOOKUPS)
        .collect()
}

/// What the releases have that a command wanted to load files from, if one was not found.
/// `is_missing` says that a download is known to have failed.
pub(crate) async fn after_command(
    script: &str,
    output: &str,
    is_missing: bool,
    outside: bool,
    context: &ToolContext,
) -> Option<String> {
    if !(is_missing || says_not_found(output)) || !can_reach_github(context, outside) {
        return None;
    }
    let mut found = Vec::new();
    for link in links(script) {
        found.extend(link.look_up().await);
    }
    (!found.is_empty()).then(|| found.join("\n\n"))
}

fn says_not_found(output: &str) -> bool {
    // curl --silent --fail only says it with its exit code.
    output.contains("404")
        || output.to_lowercase().contains("not found")
        || output.contains("[exit code 22")
}

/// A command must not get something out of its sandbox by having Pony look it up.
fn can_reach_github(context: &ToolContext, outside: bool) -> bool {
    match &context.sandbox {
        Some(sandbox) if !outside && sandbox.blocks_network() => {
            let mut hosts = sandbox.hosts().iter();
            hosts.any(|host| HOSTS.contains(&host.as_str()))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    use super::*;
    use crate::testing::Project;

    fn link(url: &str) -> Option<Link> {
        Link::of(&Url::parse(url).unwrap())
    }

    fn release(tag: &str, files: &[&str]) -> String {
        let base = format!("https://github.com/godotengine/godot/releases/download/{tag}");
        let file = |name: &&str| format!(r#"{{"browser_download_url": "{base}/{name}"}}"#);
        let files: Vec<_> = files.iter().map(file).collect();
        let files = files.join(",");
        format!(r#"{{"tag_name": "{tag}", "assets": [{files}]}}"#)
    }

    /// Answers like GitHub: with the text of a path, or that there is no such thing.
    fn serve(pages: Vec<(&'static str, String)>) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let first = lines.next().unwrap().unwrap();
                let _ = lines.map_while(Result::ok).find(String::is_empty);
                let path = first.split(' ').nth(1).unwrap();
                let page = pages.iter().find(|(name, _)| *name == path);
                let (status, body) = match page {
                    Some((_, body)) => ("200 OK", body.as_str()),
                    None => ("404 Not Found", "{}"),
                };
                let head = "content-type: application/json\r\nconnection: close";
                let len = body.len();
                let answer =
                    format!("HTTP/1.1 {status}\r\n{head}\r\ncontent-length: {len}\r\n\r\n");
                stream.write_all((answer + body).as_bytes()).unwrap();
            }
        });
        address
    }

    const GUESS: &str = "https://github.com/godotengine/godot/releases/download/4.3-stable/\
                         Godot_v4.3-stable_windows.exe.zip";

    #[tokio::test]
    async fn a_wrong_name_shows_the_right_ones() {
        let files = ["SHA512-SUMS.txt", "Godot_v4.3-stable_win64.exe.zip"];
        let api = serve(vec![(
            "/repos/godotengine/godot/releases/tags/4.3-stable",
            release("4.3-stable", &files),
        )]);
        let text = link(GUESS).unwrap().look_up_at(&api).await.unwrap();
        assert!(text.contains("no file Godot_v4.3-stable_windows.exe.zip"));
        let right = text.find("Godot_v4.3-stable_win64.exe.zip").unwrap();
        assert!(right < text.find("SHA512-SUMS.txt").unwrap(), "{text}");

        let right = GUESS.replace("windows", "win64");
        assert_eq!(link(&right).unwrap().look_up_at(&api).await, None);
    }

    #[tokio::test]
    async fn a_wrong_release_or_project_is_named() {
        let newest = release("4.4-stable", &["Godot_v4.4-stable_win64.exe.zip"]);
        let api = serve(vec![(
            "/repos/godotengine/godot/releases?per_page=10",
            format!("[{newest}]"),
        )]);
        let text = link(GUESS).unwrap().look_up_at(&api).await.unwrap();
        assert!(text.contains("no release 4.3-stable"), "{text}");
        assert!(text.contains("Godot_v4.4-stable_win64.exe.zip"), "{text}");
        let other = link("https://github.com/godot/godot/releases").unwrap();
        let text = other.look_up_at(&api).await.unwrap();
        assert!(text.contains("no public project godot/godot"), "{text}");
        let text = other.look_up_at("http://127.0.0.1:1").await.unwrap();
        assert!(text.contains("could not look up"), "{text}");
    }

    #[test]
    fn links_to_releases_are_understood() {
        let is = |url: &str, tag: Option<&str>, file: Option<&str>| {
            let link = link(&format!("https://github.com/a/b/releases{url}")).unwrap();
            assert_eq!(link.project, "a/b");
            assert_eq!((link.tag.as_deref(), link.file.as_deref()), (tag, file));
        };
        is("", None, None);
        is("/latest", None, None);
        is("/tag/v1", Some("v1"), None);
        is("/latest/download/x.zip", None, Some("x.zip"));
        is("/download/v1/x%2B1.zip", Some("v1"), Some("x%2B1.zip"));
        is("/download/cli/v1/x.zip", Some("cli/v1"), Some("x.zip"));
        is("/download/$TAG/x.zip", None, Some("x.zip"));
        is("/download/v1/x-${V}.zip", Some("v1"), None);
        for other in [
            "github.com/a/b",
            "example.com/a/b/releases",
            "github.com/$A/b/releases",
        ] {
            assert_eq!(link(&format!("https://{other}")), None, "{other}");
        }
    }

    #[tokio::test]
    async fn only_failed_downloads_are_looked_up() {
        let script =
            format!("curl -LO '{GUESS}' || curl -LO \"{GUESS}\"; curl https://github.com/a/b");
        assert_eq!(links(&script), [link(GUESS).unwrap()]);
        for output in [
            "curl: (22) The requested URL returned error: 404",
            "The remote server returned an error: (404) Not Found.",
            "[exit code 22]",
        ] {
            assert!(says_not_found(output), "{output}");
        }
        let project = Project::new(&[]);
        let found = after_command(&script, "done", false, false, &project.context).await;
        assert_eq!(found, None);
    }
}

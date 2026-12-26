//! Reading web pages.

use std::{sync::LazyLock, time::Duration};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use reqwest::{Client, Response, StatusCode, Url, header, redirect};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, again, github::Link, parse,
    passages,
};

const MAX_BODY_BYTES: usize = 5 * 1024 * 1024;
const MAX_PAGE_BYTES: usize = 20_000;
/// How much comes back of a page in which the model looks for something.
const MAX_FOUND_BYTES: usize = 6_000;
/// The main part of a page has at least this much text. Otherwise scripts fill it, or it is a trick.
const MIN_MAIN_BYTES: usize = 200;
const MAX_REDIRECTS: usize = 5;
const TIME_LIMIT: Duration = Duration::from_secs(30);

pub struct WebFetch;

#[derive(Deserialize)]
struct Input {
    url: String,
    #[serde(default)]
    offset: usize,
    #[serde(default)]
    find: Option<String>,
}

struct Fetch {
    url: Url,
    offset: usize,
    find: Option<String>,
}

/// The name of the site, with the port if it is an unusual one.
pub(crate) fn site(url: &Url) -> String {
    let host = url.host_str().unwrap_or_default();
    match url.port() {
        Some(port) => format!("{host}:{port}"),
        None => host.into(),
    }
}

impl Tool for WebFetch {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_fetch".into(),
            description:
                "Loads a web page or a text file from the web and returns it as Markdown. \
                          Use it for documentation and for links from the person. For a \
                          release on GitHub, it also lists the files to download. It cannot sign \
                          in or run scripts. Say in find what you need from the page, and you get only \
                          the parts of a long page that fit. Without it, a long page comes in \
                          parts: use offset for the rest."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "url": {"type": "string"},
                    "find": {
                        "type": "string",
                        "description": "Words that the part you need should have, such as the \
                                        name of a function",
                    },
                    "offset": {
                        "type": "integer", "minimum": 0,
                        "description": "Where to start, as given at the end of the part before",
                    },
                },
                "required": ["url"],
                "additionalProperties": false,
            }),
        }
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let input: Input = parse(input)?;
        let url = Url::parse(&input.url).map_err(|error| format!("Invalid address: {error}"))?;
        if !matches!(url.scheme(), "http" | "https") || !url.has_host() {
            return Err("Only http and https addresses work.".into());
        }
        if !url.username().is_empty() || url.password().is_some() {
            return Err("The address must not contain a user name or password.".into());
        }
        Ok(Prepared {
            access: Access::Fetch(site(&url)),
            title: format!("Load {url}"),
            diff: None,
            action: Box::new(Fetch {
                url,
                offset: input.offset,
                find: input.find.filter(|words| !words.trim().is_empty()),
            }),
        })
    }
}

#[async_trait]
impl Action for Fetch {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        let result = tokio::select! {
            () = running.cancel.cancelled() => Err("The user stopped this.".into()),
            result = tokio::time::timeout(TIME_LIMIT, load_with_files(self.url)) => {
                result.unwrap_or_else(|_| Err("The site took too long to answer.".into()))
            }
        };
        match result {
            Ok(text) => {
                let max = context.result_limit(MAX_PAGE_BYTES);
                ToolOutput::ok(match &self.find {
                    Some(words) => fitting(&text, words, self.offset, max),
                    None => part(&text, self.offset, max),
                })
            }
            Err(message) => ToolOutput::error(message),
        }
    }
}

/// Redirects are followed by hand, because the user allowed only one site.
static CLIENT: LazyLock<Result<Client, String>> = LazyLock::new(|| {
    Client::builder()
        .user_agent(concat!("pony/", env!("CARGO_PKG_VERSION")))
        .redirect(redirect::Policy::none())
        .build()
        .map_err(|error| error.to_string())
});

/// Loads a page. For releases on GitHub, their files come first, because the page does not have them.
async fn load_with_files(url: Url) -> Result<String, String> {
    let link = Link::of(&url);
    let page = load(url).await;
    let Some(link) = link else {
        return page;
    };
    let files = link.look_up().await;
    let files = files.map_or(String::new(), |files| format!("{files}\n\n"));
    match page {
        Ok(page) => Ok(files + &page),
        Err(error) => Err(files + &error),
    }
}

async fn load(url: Url) -> Result<String, String> {
    let (status, text) = get(url).await?;
    match status.is_success() {
        true => Ok(text),
        false => Err(format!(
            "The site answered {status}.\n{}",
            part(&text, 0, MAX_PAGE_BYTES)
        )),
    }
}

/// What the site answers, as Markdown if it is a page.
pub(crate) async fn get(mut url: Url) -> Result<(StatusCode, String), String> {
    let client = CLIENT.as_ref().map_err(Clone::clone)?;
    let allowed = site(&url);
    for _ in 0..=MAX_REDIRECTS {
        let accept = "text/markdown, text/html;q=0.9, text/*;q=0.8, application/json;q=0.8";
        let request = || client.get(url.clone()).header(header::ACCEPT, accept);
        let response = again::send(request).await;
        let response = response.map_err(|error| explain(&error))?;
        let status = response.status();
        if !status.is_redirection() {
            return Ok((status, read(response).await?));
        }
        let target = response.headers().get(header::LOCATION);
        let target = target.and_then(|target| target.to_str().ok());
        let target = target.and_then(|target| url.join(target).ok());
        url = target.ok_or_else(|| format!("The site answered {status} without an address."))?;
        if site(&url) != allowed || !matches!(url.scheme(), "http" | "https") {
            return Err(format!(
                "The page moved to another site. Load {url} instead if you need it."
            ));
        }
    }
    Err("The site redirects too often.".into())
}

/// The error with its causes, which say what went wrong.
pub(crate) fn explain(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut source = std::error::Error::source(error);
    while let Some(cause) = source {
        text = format!("{text}: {cause}");
        source = cause.source();
    }
    text
}

async fn read(mut response: Response) -> Result<String, String> {
    let kind = response.headers().get(header::CONTENT_TYPE);
    let kind = kind.and_then(|kind| kind.to_str().ok()).unwrap_or("");
    let kind = kind.split(';').next().unwrap_or("").trim().to_lowercase();
    let html = matches!(&*kind, "text/html" | "application/xhtml+xml");
    let text = kind.is_empty()
        || kind.starts_with("text/")
        || ["json", "xml", "javascript", "yaml", "toml"]
            .iter()
            .any(|name| kind.ends_with(name));
    if !html && !text {
        return Err(format!("This is not text, but {kind}."));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|error| explain(&error))? {
        body.extend_from_slice(&chunk);
        if body.len() > MAX_BODY_BYTES {
            return Err("The page is larger than 5 MB.".into());
        }
    }
    let body = String::from_utf8_lossy(&body).into_owned();
    if !html {
        return Ok(body);
    }
    let skipped = vec![
        "head", "script", "style", "noscript", "svg", "iframe", "nav", "footer",
    ];
    let converter = htmd::HtmlToMarkdown::builder().skip_tags(skipped).build();
    let convert = |html: &str| {
        let markdown = converter.convert(html);
        markdown.map_err(|error| format!("The page cannot be read: {error}"))
    };
    if let Some(main) = main_part(&body) {
        let text = convert(main)?;
        if text.trim().len() >= MIN_MAIN_BYTES {
            return Ok(text);
        }
    }
    convert(&body)
}

/// The part of a page that it marks as its content, without the menus around it.
fn main_part(html: &str) -> Option<&str> {
    // This keeps the length, so places in one are places in the other.
    let lower = html.to_ascii_lowercase();
    let mut starts = lower.match_indices("<main").map(|(start, _)| start);
    let start = starts.find(|start| {
        let next = lower.as_bytes().get(start + "<main".len());
        next.is_some_and(|next| *next == b'>' || next.is_ascii_whitespace())
    })?;
    let end = lower.rfind("</main>")?;
    html.get(start..end)
}

/// The parts of a page after `offset` that fit `words`. A short page comes as a whole.
fn fitting(text: &str, words: &str, offset: usize, max: usize) -> String {
    let max = max.min(MAX_FOUND_BYTES);
    let start = text.ceil_char_boundary(offset.min(text.len()));
    let rest = &text[start..];
    if rest.len() <= max {
        return part(text, offset, max);
    }
    match passages::find(rest, words, max) {
        Some(found) => format!(
            "{found}\n\n[These are the parts that fit \"{words}\", out of {} bytes. If what you need \
             is not here, load the page again with other words in find, or without find to read all \
             of it.]",
            text.len()
        ),
        None => format!(
            "[Nothing on the page fits \"{words}\". This is its beginning.]\n\n{}",
            part(text, offset, max)
        ),
    }
}

fn part(text: &str, offset: usize, max: usize) -> String {
    let start = text.ceil_char_boundary(offset.min(text.len()));
    let end = text.floor_char_boundary((start + max).min(text.len()));
    match (&text[start..end], end == text.len()) {
        (part, _) if part.trim().is_empty() => "(there is no text here)".into(),
        (part, true) => part.into(),
        (part, false) => format!("{part}\n\n[The page goes on. Continue with offset {end}.]"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader, Write},
        net::TcpListener,
        thread,
    };

    /// Gives these answers, one for each request.
    fn serve(answers: Vec<String>) -> Url {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/start", listener.local_addr().unwrap());
        thread::spawn(move || {
            for answer in answers {
                let (mut stream, _) = listener.accept().unwrap();
                let lines = BufReader::new(stream.try_clone().unwrap()).lines();
                let _ = lines.map_while(Result::ok).find(String::is_empty);
                stream.write_all(answer.as_bytes()).unwrap();
            }
        });
        Url::parse(&url).unwrap()
    }

    fn answer(head: &str, body: &str) -> String {
        let len = body.len();
        format!("HTTP/1.1 {head}\r\ncontent-length: {len}\r\nconnection: close\r\n\r\n{body}")
    }

    #[tokio::test]
    async fn a_page_becomes_markdown() {
        let page = "<head><title>x</title></head><h1>Hi</h1><script>bad()</script><p>A <b>b</b>";
        let url = serve(vec![
            answer("302 Found\r\nlocation: /next", ""),
            answer("200 OK\r\ncontent-type: text/html; charset=utf-8", page),
        ]);
        assert_eq!(load(url).await.unwrap().trim(), "# Hi\n\nA **b**");
    }

    #[tokio::test]
    async fn another_site_is_not_followed() {
        let moved = "302 Found\r\nlocation: http://example.com/x";
        let error = load(serve(vec![answer(moved, "")])).await.unwrap_err();
        assert!(error.contains("http://example.com/x"), "{error}");
        let image = answer("200 OK\r\ncontent-type: image/png", "x");
        assert!(
            load(serve(vec![image]))
                .await
                .unwrap_err()
                .contains("not text")
        );
        let missing = answer("404 Not Found\r\ncontent-type: text/plain", "gone");
        assert!(
            load(serve(vec![missing]))
                .await
                .unwrap_err()
                .contains("404")
        );
    }

    #[tokio::test]
    async fn menus_around_the_content_are_left_out() {
        let page = |main: &str| {
            let html = format!(
                "<header>Sign in</header><mainframe>x</mainframe><MAIN id=\"c\"><h1>Hi</h1>{main}\
                 </MAIN><div>Related</div>"
            );
            serve(vec![answer("200 OK\r\ncontent-type: text/html", &html)])
        };
        let text = load(page(&"text ".repeat(60))).await.unwrap();
        assert!(
            text.starts_with("# Hi") && !text.contains("Related"),
            "{text}"
        );
        // A main part that a script fills later says nothing.
        let text = load(page("")).await.unwrap();
        assert!(
            text.contains("Sign in") && text.contains("Related"),
            "{text}"
        );
    }

    #[test]
    fn only_what_fits_comes_from_a_long_page() {
        let other = "Something else.\n\n".repeat(1_000);
        let text = format!("{other}The limit is 42.\n\n{other}");
        let found = fitting(&text, "limit", 0, MAX_PAGE_BYTES);
        assert!(
            found.contains("The limit is 42.") && found.len() < 2_000,
            "{found}"
        );
        assert!(found.contains("with other words in find"));
        let nothing = fitting(&text, "colour", 0, MAX_PAGE_BYTES);
        assert!(nothing.starts_with("[Nothing on the page fits \"colour\""));
        assert!(nothing.contains("Continue with offset 6000"));
        // Behind the offset, there is no such part any more.
        let end = text.len() - 100;
        assert!(!fitting(&text, "limit", end, MAX_PAGE_BYTES).contains("42"));
        assert_eq!(fitting("Short.", "colour", 0, MAX_PAGE_BYTES), "Short.");
    }

    #[test]
    fn a_long_page_comes_in_parts() {
        let text = "é".repeat(MAX_PAGE_BYTES);
        let first = part(&text, 0, MAX_PAGE_BYTES);
        assert!(first.ends_with(&format!("offset {MAX_PAGE_BYTES}.]")));
        assert_eq!(
            part(&text, MAX_PAGE_BYTES, MAX_PAGE_BYTES),
            "é".repeat(MAX_PAGE_BYTES / 2)
        );
        assert!(part(&text, usize::MAX, MAX_PAGE_BYTES).contains("no text"));
    }
}

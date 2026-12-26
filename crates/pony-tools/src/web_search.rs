//! Searching the web, through a service that the user can choose.

use std::{
    fmt::Write,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use pony_protocol::model::ToolSpec;
use reqwest::{Client, RequestBuilder, StatusCode, Url, header, redirect};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::{
    Access, Action, Prepared, Running, Tool, ToolContext, ToolOutput, again, parse,
    web::{explain, site},
};

const MAX_RESULTS: usize = 6;
const MAX_TEXT_CHARS: usize = 600;
const TIME_LIMIT: Duration = Duration::from_secs(30);
/// How long searches go elsewhere after the user's own server failed.
const ELSEWHERE: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchService {
    /// Works without a key, up to a limit that Tavily does not publish.
    #[default]
    Tavily,
    Brave,
    /// A server that the user runs, or one that lets them in.
    Searxng,
    Off,
}

/// Where searches go.
#[derive(Clone)]
pub struct WebSearch {
    service: SearchService,
    /// The address that takes the searches.
    url: Url,
    key: Option<String>,
    client: Client,
    /// For a server of the user's own, which may not run.
    instead: Option<Instead>,
}

/// The service that takes the searches while the user's own server fails.
#[derive(Clone)]
struct Instead {
    search: Box<WebSearch>,
    /// When the server last failed. All sessions with this tool share it.
    failed: Arc<Mutex<Option<Instant>>>,
}

impl WebSearch {
    /// Returns `None` if searches are off. `base` is the address of a server of one's own.
    pub fn new(
        service: SearchService,
        base: Option<&str>,
        key: Option<String>,
    ) -> Result<Option<Self>, String> {
        let base = match (service, base) {
            (SearchService::Off, _) => return Ok(None),
            (_, Some(base)) => base,
            (SearchService::Tavily, None) => "https://api.tavily.com",
            (SearchService::Brave, None) => "https://api.search.brave.com",
            (SearchService::Searxng, None) => {
                return Err("searxng needs the url of a server".into());
            }
        };
        if service == SearchService::Brave && key.is_none() {
            return Err("brave needs a key: name its environment variable in key_env".into());
        }
        let path = match service {
            SearchService::Brave => "res/v1/web/search",
            _ => "search",
        };
        let url = Url::parse(&format!("{}/{path}", base.trim_end_matches('/')));
        let url = url.map_err(|error| format!("{base} is not an address: {error}"))?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(format!("{base} is not a web address"));
        }
        let client = Client::builder()
            .user_agent(concat!("pony/", env!("CARGO_PKG_VERSION")))
            // A redirect could take the key to another server.
            .redirect(redirect::Policy::none())
            .timeout(TIME_LIMIT)
            .build()
            .map_err(|error| error.to_string())?;
        let instead = match service {
            SearchService::Searxng => {
                Self::new(SearchService::Tavily, None, None)?.map(|search| Instead {
                    search: Box::new(search),
                    failed: Arc::default(),
                })
            }
            _ => None,
        };
        Ok(Some(WebSearch {
            instead,
            service,
            url,
            key,
            client,
        }))
    }

    /// Where the next search goes. This is known before the search, because the user allows each
    /// service on its own.
    fn current(&self) -> &WebSearch {
        let instead = self.instead.as_ref().filter(|instead| {
            let failed = *instead.failed.lock().unwrap();
            failed.is_some_and(|failed| failed.elapsed() < ELSEWHERE)
        });
        instead.map_or(self, |instead| &instead.search)
    }

    /// Searches, and sends the model to the other service if the user's own server fails.
    async fn search_or_switch(&self, input: &Input) -> Result<String, String> {
        let result = self.search(input).await;
        let (Err(error), Some(instead)) = (&result, &self.instead) else {
            return result;
        };
        *instead.failed.lock().unwrap() = Some(Instant::now());
        Err(format!(
            "The user's own search server failed: {error}\nSearch again now with the same words. \
             For the next minutes, searches go to {} instead.",
            site(&instead.search.url)
        ))
    }

    fn request(&self, input: &Input) -> RequestBuilder {
        let key = self.key.as_deref();
        match self.service {
            SearchService::Brave => {
                let count = MAX_RESULTS.to_string();
                let query = [
                    ("q", input.words()),
                    ("count", count),
                    ("text_decorations", "false".into()),
                ];
                let query = query
                    .each_ref()
                    .map(|(name, value)| (*name, value.as_str()));
                let request = self.client.get(self.with(&query));
                request
                    .header(header::ACCEPT, "application/json")
                    .header("X-Subscription-Token", key.unwrap_or_default())
            }
            SearchService::Searxng => {
                let words = input.words();
                let query = [("q", words.as_str()), ("format", "json")];
                let request = self.client.get(self.with(&query));
                match key {
                    Some(key) => request.bearer_auth(key),
                    None => request,
                }
            }
            _ => {
                let mut body = json!({ "query": input.query, "max_results": MAX_RESULTS });
                if let Some(site) = &input.site {
                    body["include_domains"] = json!([site]);
                }
                let request = self.client.post(self.url.clone());
                let request = match key {
                    Some(key) => request.bearer_auth(key),
                    None => request.header("X-Tavily-Access-Mode", "keyless"),
                };
                request
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(body.to_string())
            }
        }
    }

    fn with(&self, query: &[(&str, &str)]) -> Url {
        let mut url = self.url.clone();
        url.query_pairs_mut().extend_pairs(query);
        url
    }

    async fn search(&self, input: &Input) -> Result<String, String> {
        let answer = again::send(|| self.request(input)).await;
        let answer = answer.map_err(|error| explain(&error.without_url()))?;
        let status = answer.status();
        let body = answer.bytes().await;
        let body = body.map_err(|error| explain(&error.without_url()))?;
        let json: Value = serde_json::from_slice(&body).unwrap_or_default();
        if !status.is_success() {
            return Err(self.refusal(status, &json));
        }
        let (list, text) = match self.service {
            SearchService::Brave => (&json["web"]["results"], "description"),
            _ => (&json["results"], "content"),
        };
        if list.is_null() && self.service != SearchService::Brave {
            return Err("The search service sent an answer that Pony does not understand.".into());
        }
        let engines = json["unresponsive_engines"].as_array();
        let is_empty = list.as_array().is_some_and(Vec::is_empty);
        if is_empty && engines.is_some_and(|engines| !engines.is_empty()) {
            return Err("It found nothing, and search engines refused to answer it.".into());
        }
        Ok(results(list, text))
    }

    /// What the service said, and what can be done about it.
    fn refusal(&self, status: StatusCode, body: &Value) -> String {
        let detail = [
            &body["detail"]["error"],
            &body["detail"],
            &body["error"]["detail"],
            &body["message"],
        ];
        let detail = detail.iter().find_map(|value| value.as_str());
        let mut text = format!("The search service answered {status}.");
        if let Some(detail) = detail {
            let detail: String = detail.chars().take(MAX_TEXT_CHARS).collect();
            write!(text, " It says: {detail}").unwrap();
        }
        let hint = match self.service {
            SearchService::Searxng if status == StatusCode::FORBIDDEN => {
                "The server has to allow the format json in its settings."
            }
            // The next search goes to the other service.
            _ if self.instead.is_some() => return text,
            _ if status.is_server_error() => "Try again later.",
            _ => {
                "Do not search again now. The person can set up a key or another service under \
                 [search] in Pony's settings."
            }
        };
        if self.instead.is_some() {
            return format!("{text}\n{hint}");
        }
        format!("{text}\n{hint}\n{WITHOUT_SEARCH}")
    }
}

/// What to do instead, so that the model does not start to guess.
const WITHOUT_SEARCH: &str = "\
Only the search is refused. The rest of the internet still works, so look up what you need with \
web_fetch: on the official site or documentation, or for a project on GitHub at \
https://github.com/OWNER/NAME/releases/latest, which lists the files to download. Do not guess links, \
file names or versions.";

/// Said below the results, because models tend to go on with the short texts alone.
const OPEN_A_PAGE: &str = "\nThese texts are only short extracts. If one of the pages fits, load it with \
                           web_fetch before you rely on it. If none is about what you meant, search \
                           again with its name in the query.\n";

fn results(list: &Value, text_field: &str) -> String {
    let mut text = String::new();
    let entries = list.as_array().into_iter().flatten().take(MAX_RESULTS);
    for (index, entry) in entries.enumerate() {
        let field = |name: &str| {
            let words = entry[name].as_str().unwrap_or_default();
            words.split_whitespace().collect::<Vec<_>>().join(" ")
        };
        let (title, url, content) = (field("title"), field("url"), field(text_field));
        writeln!(text, "{}. {title}\n   {url}", index + 1).unwrap();
        if !content.is_empty() {
            let short: String = content.chars().take(MAX_TEXT_CHARS).collect();
            let more = if short.len() < content.len() {
                "…"
            } else {
                ""
            };
            writeln!(text, "   {short}{more}").unwrap();
        }
    }
    match text.is_empty() {
        true => "Nothing was found. Try other words.".into(),
        false => text + OPEN_A_PAGE,
    }
}

#[derive(Deserialize)]
struct Input {
    query: String,
    #[serde(default)]
    site: Option<String>,
}

impl Input {
    /// The query for a service that takes the site as a part of it.
    fn words(&self) -> String {
        match &self.site {
            Some(site) => format!("{} site:{site}", self.query),
            None => self.query.clone(),
        }
    }
}

struct Search {
    search: WebSearch,
    input: Input,
}

impl Tool for WebSearch {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "web_search".into(),
            description: format!(
                "Searches the web and returns up to {MAX_RESULTS} pages, each with a short text. \
                 Use it for what the project cannot tell you, such as how something real works, a \
                 library's current interface or an error message. Name what it is about in the \
                 query. The short text rarely has the details, so load the best page with \
                 web_fetch. The query goes to another company, so leave out secrets and private \
                 code."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {"type": "string", "description": "The name of what it is about, and the one thing you want to know about it"},
                    "site": {"type": "string", "description": "Only search this site, such as docs.rs"},
                },
                "required": ["query"],
                "additionalProperties": false,
            }),
        }
    }

    fn is_read_only(&self) -> bool {
        true
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let mut input: Input = parse(input)?;
        input.query = input.query.trim().into();
        if input.query.is_empty() {
            return Err("The query is empty.".into());
        }
        input.site = input.site.filter(|site| !site.trim().is_empty());
        let mut title = format!("Search the web for {}", input.query);
        if let Some(site) = &input.site {
            write!(title, " on {site}").unwrap();
        }
        let search = self.current().clone();
        if self.instead.is_some() && search.instead.is_none() {
            write!(title, " with {}", site(&search.url)).unwrap();
        }
        let access = Access::Fetch(site(&search.url));
        Ok(Prepared::new(access, title, Search { search, input }))
    }
}

#[async_trait]
impl Action for Search {
    async fn run(self: Box<Self>, _: &ToolContext, running: Running) -> ToolOutput {
        let result = tokio::select! {
            () = running.cancel.cancelled() => Err("The user stopped this.".into()),
            result = self.search.search_or_switch(&self.input) => result,
        };
        result.map_or_else(ToolOutput::error, ToolOutput::ok)
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread::{self, JoinHandle},
    };

    use super::*;
    use crate::testing::Project;

    /// Answers one request, and returns it.
    fn serve(status: &str, body: &str) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let answer = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = Vec::new();
            let mut buffer = [0; 4096];
            loop {
                let count = stream.read(&mut buffer).unwrap();
                request.extend_from_slice(&buffer[..count]);
                let text = String::from_utf8_lossy(&request).to_lowercase();
                let Some(end) = text.find("\r\n\r\n") else {
                    continue;
                };
                let length = text.split("content-length: ").nth(1);
                let length = length.and_then(|rest| rest.lines().next()?.parse().ok());
                if request.len() >= end + 4 + length.unwrap_or(0) {
                    break;
                }
            }
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(request).unwrap()
        });
        (address, server)
    }

    async fn search(
        service: SearchService,
        key: Option<&str>,
        status: &str,
        body: &str,
    ) -> (ToolOutput, String) {
        let (address, server) = serve(status, body);
        let tool = WebSearch::new(service, Some(&address), key.map(String::from));
        let tool = tool.unwrap().unwrap();
        let input = json!({"query": "tokio select", "site": "docs.rs"});
        let output = Project::new(&[]).call(&tool, input).await;
        (output, server.join().unwrap())
    }

    #[tokio::test]
    async fn each_service_is_asked_in_its_own_way() {
        let found = r#"[{"title": "Select", "url": "https://docs.rs/x", "content": "Waits  on\n many", "description": "Waits on many"}]"#;
        let expected = format!("1. Select\n   https://docs.rs/x\n   Waits on many\n{OPEN_A_PAGE}");
        let plain = format!(r#"{{"results": {found}}}"#);

        let (output, request) = search(SearchService::Tavily, None, "200 OK", &plain).await;
        assert_eq!(output.text, expected);
        let request = request.to_lowercase();
        assert!(request.starts_with("post /search "));
        assert!(request.contains("x-tavily-access-mode: keyless"));
        assert!(request.contains(r#""include_domains":["docs.rs"]"#));

        let (_, request) = search(SearchService::Tavily, Some("k1"), "200 OK", &plain).await;
        let request = request.to_lowercase();
        assert!(request.contains("authorization: bearer k1") && !request.contains("keyless"));

        let (output, request) = search(SearchService::Searxng, None, "200 OK", &plain).await;
        assert_eq!(output.text, expected);
        assert!(request.starts_with("GET /search?q=tokio+select+site%3Adocs.rs&format=json "));

        let web = format!(r#"{{"web": {plain}}}"#);
        let (output, request) = search(SearchService::Brave, Some("k2"), "200 OK", &web).await;
        assert_eq!(output.text, expected);
        assert!(request.starts_with("GET /res/v1/web/search?q=tokio+select"));
        assert!(request.to_lowercase().contains("x-subscription-token: k2"));
    }

    #[tokio::test]
    async fn a_refusal_says_what_to_do() {
        let body = r#"{"detail": {"error": "Too many searches today."}}"#;
        let status = "429 Too Many Requests";
        let (output, _) = search(SearchService::Tavily, None, status, body).await;
        assert!(output.is_error && output.text.contains("Too many searches today."));
        assert!(output.text.contains("Do not search again"));
        assert!(output.text.contains("web_fetch") && output.text.contains("Do not guess"));
        let (output, _) = search(SearchService::Searxng, None, "403 Forbidden", "no").await;
        assert!(output.text.contains("format json"));
        assert!(!output.text.contains("Do not") && !output.text.contains("web_fetch"));
        let (output, _) = search(SearchService::Tavily, None, "200 OK", "hello").await;
        assert!(output.is_error);
        let (output, _) = search(SearchService::Tavily, None, "200 OK", r#"{"results": []}"#).await;
        assert!(output.text.contains("Nothing was found"));
    }

    #[tokio::test]
    async fn another_service_helps_when_the_own_server_fails() {
        let empty = r#"{"results": [], "unresponsive_engines": [["bing", "CAPTCHA"]]}"#;
        for (status, body) in [("500 Internal Server Error", ""), ("200 OK", empty)] {
            let (address, server) = serve(status, body);
            let tool = WebSearch::new(SearchService::Searxng, Some(&address), None);
            let tool = tool.unwrap().unwrap();
            let project = Project::new(&[]);
            let prepare = |tool: &WebSearch| {
                tool.prepare(json!({"query": "x"}), &project.context)
                    .unwrap()
            };
            let own = address.trim_start_matches("http://");
            assert_eq!(prepare(&tool).access, Access::Fetch(own.into()));

            let output = project.call(&tool, json!({"query": "x"})).await;
            server.join().unwrap();
            assert!(output.is_error && output.text.contains("Search again now"));
            // The user is asked about the other service, and sees its name.
            let next = prepare(&tool.clone());
            assert_eq!(next.access, Access::Fetch("api.tavily.com".into()));
            assert!(next.title.contains("with api.tavily.com"));

            let failed = Instant::now().checked_sub(ELSEWHERE);
            *tool.instead.as_ref().unwrap().failed.lock().unwrap() = failed;
            assert_eq!(prepare(&tool).access, Access::Fetch(own.into()));
        }
    }

    #[test]
    fn a_service_needs_its_settings() {
        assert!(
            WebSearch::new(SearchService::Off, None, None)
                .unwrap()
                .is_none()
        );
        assert!(WebSearch::new(SearchService::Brave, None, None).is_err());
        assert!(WebSearch::new(SearchService::Searxng, None, None).is_err());
        assert!(WebSearch::new(SearchService::Searxng, Some("file:///x"), None).is_err());
    }

    #[test]
    fn the_user_is_asked_about_the_service() {
        let tool = WebSearch::new(SearchService::Tavily, None, None)
            .unwrap()
            .unwrap();
        let project = Project::new(&[]);
        let prepared = tool
            .prepare(json!({"query": "x"}), &project.context)
            .unwrap();
        assert_eq!(prepared.access, Access::Fetch("api.tavily.com".into()));
        assert!(
            tool.prepare(json!({"query": " "}), &project.context)
                .is_err()
        );
    }
}

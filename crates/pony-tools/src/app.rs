//! Opening what the model builds, to look at it and to use it.

use std::{
    path::PathBuf,
    sync::{Arc, atomic::Ordering},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use pony_apps::{App, Do, Look, Page, PageOptions, Step, Terminal, parse_size};
use pony_protocol::model::ToolSpec;
use pony_sandbox::Sandbox;
use reqwest::Url;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{net::TcpStream, sync::Mutex, time::sleep};

use crate::{
    Access, Action, Background, Prepared, Running, Tool, ToolContext, ToolOutput, clip, parse,
    paths,
    shell::{self, failure_hint, without_colors},
    web::site,
};

/// The tools here.
pub const NAMES: [&str; 2] = ["open_app", "use_app"];

const MAX_OPEN: usize = 3;
const MAX_STEPS: usize = 30;
const MAX_LOOK_BYTES: usize = 10_000;
const MAX_LOG_BYTES: usize = 3_000;
/// A first start may have to build something.
const SERVER_TIME: Duration = Duration::from_secs(120);
const WINDOW_SIZE: (u32, u32) = (1280, 720);
const TERMINAL_SIZE: (u32, u32) = (100, 30);

/// How to reach a window that ignores what comes from the background.
const REAL: &str = "\n\
    Steps in a window go to it in the background, so the person can go on working. Some programs ignore \
    that, for example when you draw, use a shortcut such as Ctrl+A or play. Only then set real to true. \
    The window comes to the front, and the step uses the real mouse and keyboard, which the person then \
    cannot use. They get them back after the call, so take steps that belong together, such as opening a menu and \
    choosing something, in one call.";

/// What the model has opened. It ends with the session.
#[derive(Default)]
pub struct Apps(Mutex<State>);

#[derive(Default)]
struct State {
    last: usize,
    open: Vec<Opened>,
}

struct Opened {
    id: usize,
    name: String,
    app: Box<dyn App>,
    server: Option<Server>,
    /// Whether it is a window on the screen of the person.
    is_window: bool,
    /// Whether it was open when the model had finished its work. The person may be using it now.
    is_left: bool,
}

impl Opened {
    /// Says so before a window goes away that the person may be using. The model can do it anyway,
    /// because the person may have asked for it.
    fn guard(&mut self) -> Result<(), String> {
        match std::mem::take(&mut self.is_left) {
            false => Ok(()),
            true => Err(format!(
                "Nothing was done. App {} has been open since you finished your work before, so the \
                 person may be using it now, and this would close it. Only if they want that, make \
                 the same call again. Otherwise leave it open, and go on without this. Do not end it \
                 with a command either.",
                self.id
            )),
        }
    }
}

impl Apps {
    /// The model has finished its work. What is still open is for the person now.
    pub async fn leave_to_person(&self) {
        for open in &mut self.0.lock().await.open {
            open.is_left = open.is_window;
        }
    }
}

/// The background command that serves a page. It ends with the app.
struct Server {
    id: usize,
    background: Arc<Background>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.background.drop_job(self.id);
    }
}

impl Opened {
    async fn close(self, context: &ToolContext) {
        drop(self.app);
        if let Some(server) = self.server {
            let id = server.id;
            drop(server);
            // The next one may need the same port.
            context.background.wait(id).await;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Web,
    Terminal,
    Window,
}

pub struct OpenApp {
    /// `None` if commands run without limits.
    sandboxed: Option<Limits>,
}

#[derive(Clone, Copy)]
struct Limits {
    /// Whether a server in the sandbox cannot be reached from outside.
    hides_servers: bool,
}

impl OpenApp {
    pub fn new(sandbox: Option<&Sandbox>) -> Self {
        OpenApp {
            sandboxed: sandbox.map(limits),
        }
    }
}

fn limits(sandbox: &Sandbox) -> Limits {
    Limits {
        // On Windows a command only cannot get out. Elsewhere it has a network of its own.
        hides_servers: sandbox.blocks_network() && !cfg!(windows),
    }
}

#[derive(Deserialize)]
struct OpenInput {
    #[serde(default)]
    address: Option<String>,
    #[serde(default)]
    command: Option<String>,
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    size: Option<String>,
    #[serde(default)]
    outside_sandbox: bool,
}

struct Open {
    name: String,
    kind: Kind,
    /// `None` if the server has to say it.
    address: Option<Url>,
    command: Option<String>,
    outside: bool,
    size: (u32, u32),
    /// A site that is not on this computer.
    site: Option<String>,
}

impl Tool for OpenApp {
    fn spec(&self) -> ToolSpec {
        let windows = match cfg!(windows) {
            true => {
                "\n- A program with a window of its own: set command and kind \"window\". It opens on \
                 the person's screen."
            }
            false => "",
        };
        let kinds: &[&str] = match cfg!(windows) {
            true => &["web", "terminal", "window"],
            false => &["web", "terminal"],
        };
        let mut spec = ToolSpec {
            name: NAMES[0].into(),
            description: format!(
                "Opens an app that you work on, so that you can see it and use it as a person \
                 would. It returns what is on the screen and all errors, such as those in the \
                 console of a page. Then go on with use_app.\n\
                 - A page: set address to an HTML file or to a server that runs, such as \
                 http://localhost:5173. If the page needs a server that does not run yet, set \
                 command too, such as \"npm run dev\". The server ends with the app.\n\
                 - A program in a terminal that asks something or fills the screen: set command and \
                 kind \"terminal\". Use shell for one that only prints.{windows}\n\
                 If a command writes a log, let it do so in the temporary folder, not \
                 in .pony."
            ),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "address": {"type": "string", "description": "The path of an HTML file, or a web address"},
                    "command": {"type": "string", "description": "What starts the app or its server"},
                    "kind": {"type": "string", "enum": kinds, "description": "Default: web"},
                    "size": {
                        "type": "string",
                        "description": "The size of the window, such as 390x844 for a phone, or the columns and rows of the terminal",
                    },
                },
                "additionalProperties": false,
            }),
        };
        if self.sandboxed.is_some() {
            spec.input_schema["properties"]["outside_sandbox"] = json!({
                "type": "boolean",
                "description": "Run the command without the sandbox. Only if it cannot work in it.",
            });
        }
        spec
    }

    fn prepare(&self, input: Value, context: &ToolContext) -> Result<Prepared, String> {
        let input: OpenInput = parse(input)?;
        let filled = |text: Option<String>| {
            let text = text.map(|text| text.trim().to_owned());
            text.filter(|text| !text.is_empty())
        };
        let (address, command) = (filled(input.address), filled(input.command));
        let kind = match (input.kind, &address, &command) {
            (Some(kind), ..) => kind,
            (None, Some(_), _) => Kind::Web,
            (None, None, Some(_)) => {
                return Err(
                    "Say which kind of app the command starts: web, terminal or window.".into(),
                );
            }
            (None, None, None) => return Err("Set address, command or both.".into()),
        };
        if kind == Kind::Window && !cfg!(windows) {
            return Err(
                "Pony can only use programs with a window on Windows so far. If the app \
                        also runs as a page or in a terminal, open that. Otherwise say in your \
                        answer that nobody has looked at it."
                    .into(),
            );
        }
        if kind != Kind::Web && (address.is_some() || command.is_none()) {
            return Err("This kind of app needs a command, and no address.".into());
        }
        if command
            .as_ref()
            .is_some_and(|command| command.contains('\0'))
        {
            return Err("The command contains a null character.".into());
        }
        let default = match kind {
            Kind::Terminal => TERMINAL_SIZE,
            _ => WINDOW_SIZE,
        };
        let size = input.size.as_deref().map_or(Ok(default), parse_size)?;

        let (mut url, mut file) = (None, None);
        if let Some(address) = &address {
            let (address, path) = read_address(address, context)?;
            (url, file) = (Some(address), path);
        }
        let is_local = file.is_some() || url.as_ref().is_none_or(is_local);
        if command.is_some() && (!is_local || file.is_some()) {
            return Err(
                "With a command, the address has to be the one of its server, such as \
                        http://localhost:5173."
                    .into(),
            );
        }
        if kind == Kind::Web && url.is_none() && command.is_none() {
            return Err("Set the address of the page.".into());
        }
        // A program that shows itself cannot do that from inside the sandbox.
        let limits = context.sandbox.as_deref().map(limits);
        let outside = limits.is_some_and(|limits| {
            input.outside_sandbox
                || match kind {
                    Kind::Web => limits.hides_servers,
                    Kind::Terminal => cfg!(windows),
                    Kind::Window => true,
                }
        });
        let site = url.as_ref().filter(|_| !is_local).map(site);
        let shown = match (&file, &url) {
            (Some(path), _) => Some(paths::display(&context.root, path)),
            (None, url) => url.as_ref().map(Url::to_string),
        };
        let access = match (&command, file, &url) {
            (Some(command), ..) if outside => Access::Unsandboxed(command.clone()),
            (Some(command), ..) => Access::Shell(command.clone()),
            (None, Some(path), _) => Access::Read(path),
            (None, None, Some(url)) => Access::Fetch(crate::web::site(url)),
            (None, None, None) => return Err("Set the address of the page.".into()),
        };
        let what = match (&command, &shown) {
            (Some(command), _) => command.lines().next().unwrap_or_default().to_owned(),
            (None, Some(shown)) => shown.clone(),
            (None, None) => String::new(),
        };
        let mut title = format!("Open {what}");
        if let (Some(_), Some(shown)) = (&command, &shown) {
            title.push_str(&format!(" at {shown}"));
        }
        if outside && command.is_some() {
            title.push_str(" (outside the sandbox)");
        }
        Ok(Prepared::new(
            access,
            title,
            Open {
                name: what,
                kind,
                address: url,
                command,
                outside,
                size,
                site,
            },
        ))
    }
}

/// Reads an address, or the path of a file in the project. A file comes with its path.
fn read_address(text: &str, context: &ToolContext) -> Result<(Url, Option<PathBuf>), String> {
    let lower = text.to_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        let mut url = Url::parse(text).map_err(|error| format!("Invalid address: {error}"))?;
        if !url.username().is_empty() || url.password().is_some() {
            return Err("The address must not contain a user name or password.".into());
        }
        // Servers print this for all addresses, but it is none to go to.
        if url.host_str() == Some("0.0.0.0") {
            let _ = url.set_host(Some("127.0.0.1"));
        }
        return Ok((url, None));
    }
    let starts_like_a_host = ["localhost", "127.0.0.1", "[::1]"];
    if starts_like_a_host
        .iter()
        .any(|host| lower.starts_with(host))
    {
        return read_address(&format!("http://{text}"), context);
    }
    // A page can get something with its address, such as `index.html?level=2`.
    let from_url = Url::parse(text).ok().filter(|url| url.scheme() == "file");
    let (path, rest) = match &from_url {
        Some(url) => {
            let path = url.to_file_path().map_err(|()| "Invalid address.")?;
            (path.to_string_lossy().into_owned(), "")
        }
        None => match text
            .find(['?', '#'])
            .filter(|_| !paths::resolve(&context.root, text).is_ok_and(|path| path.exists()))
        {
            Some(at) => (text[..at].to_owned(), &text[at..]),
            None => (text.to_owned(), ""),
        },
    };
    let mut path = paths::resolve(&context.root, &path)?;
    if path.is_dir() {
        path.push("index.html");
    }
    if !path.is_file() {
        return Err(format!(
            "There is no file {}.",
            paths::display(&context.root, &path)
        ));
    }
    let mut url = Url::from_file_path(&path).map_err(|()| "This file has no address.")?;
    if let Some(url) = &from_url {
        // Only the path was checked.
        let (query, fragment) = (url.query(), url.fragment());
        let mut own = Url::from_file_path(&path).map_err(|()| "This file has no address.")?;
        own.set_query(query);
        own.set_fragment(fragment);
        return Ok((own, Some(path)));
    }
    if !rest.is_empty() {
        url = url.join(rest).map_err(|error| error.to_string())?;
    }
    Ok((url, Some(path)))
}

fn is_local(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let ip = host.trim_start_matches('[').trim_end_matches(']').parse();
    host == "localhost"
        || host.ends_with(".localhost")
        || ip.is_ok_and(|ip: std::net::IpAddr| ip.is_loopback())
}

#[async_trait]
impl Action for Open {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        tokio::select! {
            () = running.cancel.cancelled() => ToolOutput::error("The user stopped this."),
            output = self.open(context) => output.unwrap_or_else(ToolOutput::error),
        }
    }
}

impl Open {
    async fn open(&self, context: &ToolContext) -> Result<ToolOutput, String> {
        let mut state = context.apps.0.lock().await;
        // The same app again takes the place of the old one, whose server may hold the port.
        let known = state.open.iter().position(|open| open.name == self.name);
        let first = (state.open.len() >= MAX_OPEN).then_some(0);
        if let Some(index) = known.or(first) {
            state.open[index].guard()?;
            state.open.remove(index).close(context).await;
        }
        let (mut server, mut log) = (None, String::new());
        let app: Box<dyn App> = match (self.kind, &self.command) {
            (Kind::Web, command) => {
                let mut address = self.address.clone();
                if let Some(command) = command {
                    let started = self.start_server(context, command).await?;
                    let (found, printed) = self.wait_for_server(context, started.id).await?;
                    address = Some(found);
                    log = printed;
                    server = Some(started);
                }
                let address = address.ok_or("The address is not known.")?;
                Box::new(self.open_page(context, address).await?)
            }
            (Kind::Terminal, Some(command)) => {
                let (command, guard) = shell::command(context, command, self.outside).await?;
                let app = Terminal::open(command.as_std(), &context.root, self.size)?;
                Box::new(Guarded(app, guard))
            }
            #[cfg(windows)]
            (Kind::Window, Some(command)) => {
                let (command, _) = shell::command(context, command, self.outside).await?;
                Box::new(pony_apps::Window::open(command).await?)
            }
            _ => return Err("This kind of app cannot be opened here.".into()),
        };
        state.last += 1;
        let id = state.last;
        let mut opened = Opened {
            id,
            name: self.name.clone(),
            app,
            server,
            is_window: self.kind == Kind::Window,
            is_left: false,
        };
        let mut text = format!("Opened as app {id}.");
        if let Some(server) = &opened.server {
            text.push_str(&format!(
                " Its server is background command {}, and has printed:\n{}",
                server.id,
                clip(log.trim(), MAX_LOG_BYTES / 2)
            ));
        }
        let output = look(&mut opened, context, text).await;
        state.open.push(opened);
        output
    }

    async fn start_server(&self, context: &ToolContext, command: &str) -> Result<Server, String> {
        if let Some(address) = &self.address
            && answers(address).await
        {
            return Err(format!(
                "Something already answers at {address}. If that is your server, open the address \
                 without a command. Otherwise use another port."
            ));
        }
        let (command, guard) = shell::command(context, command, self.outside).await?;
        let background = context.background.clone();
        let id = background.start(command, self.name.clone(), guard, None)?;
        Ok(Server { id, background })
    }

    /// Waits until the server answers. Returns its address, and what it has printed.
    async fn wait_for_server(
        &self,
        context: &ToolContext,
        id: usize,
    ) -> Result<(Url, String), String> {
        let started = Instant::now();
        loop {
            let (printed, end) = context.background.peek(id)?;
            let shown = clip(printed.trim(), MAX_LOG_BYTES);
            if let Some(end) = end {
                let hint = failure_hint(context, self.outside, &printed);
                let hint = hint.map_or(String::new(), |hint| format!("\n{hint}"));
                return Err(format!(
                    "The server ended ({end}). It printed:\n{shown}{hint}"
                ));
            }
            // A server that takes another port because this one is in use says so.
            let address = self.address.clone().or_else(|| find_address(&printed));
            if let Some(address) = address
                && answers(&address).await
            {
                return Ok((address, printed));
            }
            if started.elapsed() > SERVER_TIME {
                let hint = match &self.address {
                    Some(address) => format!("Nothing answers at {address}"),
                    None => "The server did not print its address. Set address".into(),
                };
                return Err(format!("{hint}. The server printed:\n{shown}"));
            }
            sleep(Duration::from_millis(150)).await;
        }
    }

    async fn open_page(&self, context: &ToolContext, address: Url) -> Result<Page, String> {
        let root = context.root.clone();
        let own = address.to_file_path().ok();
        let may_read = move |url: &str| {
            let path = Url::parse(url).ok().and_then(|url| url.to_file_path().ok());
            let Some(path) = path else { return false };
            // The user may have allowed a page outside the project.
            if own.as_ref() == Some(&path) {
                return true;
            }
            match paths::resolve(&root, &path.to_string_lossy()) {
                Ok(path) => {
                    let folder = own.as_deref().and_then(|own| own.parent());
                    let outside = folder.filter(|folder| !folder.starts_with(&root));
                    (path.starts_with(&root) || outside.is_some_and(|f| path.starts_with(f)))
                        && !paths::is_sensitive(&path)
                }
                Err(_) => false,
            }
        };
        Page::open(PageOptions {
            address: address.into(),
            size: self.size,
            site: self.site.clone(),
            may_read: Box::new(may_read),
            root: context.root.clone(),
        })
        .await
    }
}

/// The program must not outlive what protects the project from it.
struct Guarded(Terminal, #[allow(dead_code)] Option<pony_sandbox::Guard>);

#[async_trait]
impl App for Guarded {
    async fn step(&mut self, step: &Step) -> Result<Option<String>, String> {
        self.0.step(step).await
    }

    async fn look(&mut self, max: usize, with_image: bool) -> Result<Look, String> {
        self.0.look(max, with_image).await
    }
}

/// The first address on this computer in what a server prints.
fn find_address(printed: &str) -> Option<Url> {
    let ends = |c: char| c.is_whitespace() || c.is_control() || "\"'<>,;)|".contains(c);
    let text = without_colors(printed);
    let starts = text.match_indices("http");
    starts.into_iter().find_map(|(at, _)| {
        let word = text[at..].split(ends).next()?.trim_end_matches('.');
        let mut url = Url::parse(word).ok()?;
        if matches!(url.host_str(), Some("0.0.0.0" | "[::]")) {
            url.set_host(Some("localhost")).ok()?;
        }
        (matches!(url.scheme(), "http" | "https") && is_local(&url)).then_some(url)
    })
}

/// Whether something listens at the address.
async fn answers(address: &Url) -> bool {
    let Some(port) = address.port_or_known_default() else {
        return false;
    };
    let host = address.host_str().unwrap_or_default();
    let host = host.trim_start_matches('[').trim_end_matches(']');
    // Names such as app.localhost are only known to browsers.
    let hosts = match host.parse::<std::net::IpAddr>() {
        Ok(_) => vec![host],
        Err(_) => vec!["127.0.0.1", "::1"],
    };
    for host in hosts {
        let connect = TcpStream::connect((host, port));
        let limit = Duration::from_millis(500);
        if matches!(tokio::time::timeout(limit, connect).await, Ok(Ok(_))) {
            return true;
        }
    }
    false
}

pub struct UseApp;

#[derive(Deserialize)]
struct UseInput {
    #[serde(default)]
    app: Option<usize>,
    #[serde(default)]
    steps: Vec<Step>,
}

struct Use {
    app: Option<usize>,
    steps: Vec<Step>,
}

impl Tool for UseApp {
    fn spec(&self) -> ToolSpec {
        let mut spec = ToolSpec {
            name: NAMES[1].into(),
            description:
                "Takes steps in an app that you opened with open_app, one after the other, \
                          and returns what is on the screen after them, with new errors. Without \
                          steps it only looks. After you change the files of a page, begin with \
                          reload.\n\
                          Actions:\n\
                          - click, double_click, right_click, move: target\n\
                          - type: value is the text, target the field\n\
                          - press: value is a key, such as w, Enter, ArrowUp, Ctrl+S or w+Shift; \
                          seconds holds it down\n\
                          - drag: from target to value\n\
                          - scroll: value is up, down or pixels\n\
                          - wait: seconds\n\
                          - zoom: the picture then shows only the surroundings of target, larger \
                          and with the points written on it. Use it to read something small, and \
                          before you click something that has no number\n\
                          - run_js: value is JavaScript for the page, whose result you get. Use it \
                          to read the state of an app, such as cart.total\n\
                          - resize: value is a size, such as 390x844\n\
                          - reload, close\n\
                          A target is a number from the last look, such as 12, a text that can be \
                          seen, such as Start, or a point, such as 400,300. A terminal takes only \
                          type, press, wait, resize and close."
                    .into(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "steps": {
                        "type": "array",
                        "items": {
                            "type": "object",
                            "properties": {
                                "action": {"type": "string", "enum": [
                                    "click", "double_click", "right_click", "type", "press", "move",
                                    "drag", "scroll", "wait", "zoom", "run_js", "resize", "reload", "close",
                                ]},
                                "target": {"type": "string"},
                                "value": {"type": "string"},
                                "seconds": {"type": "number", "minimum": 0, "maximum": pony_apps::MAX_SECONDS},
                            },
                            "required": ["action"],
                            "additionalProperties": false,
                        },
                    },
                    "app": {"type": "integer", "minimum": 1, "description": "Default: the one opened last"},
                },
                "required": ["steps"],
                "additionalProperties": false,
            }),
        };
        if cfg!(windows) {
            spec.description.push_str(REAL);
            spec.input_schema["properties"]["steps"]["items"]["properties"]["real"] = json!({
                "type": "boolean",
                "description": "Only for a window that ignores the step without it",
            });
        }
        spec
    }

    fn prepare(&self, input: Value, _: &ToolContext) -> Result<Prepared, String> {
        let UseInput { app, steps } = parse(input)?;
        if steps.len() > MAX_STEPS {
            return Err(format!("Take at most {MAX_STEPS} steps in one call."));
        }
        let mut title = match steps.is_empty() {
            true => "Look at the app".into(),
            false => steps.iter().map(describe).collect::<Vec<_>>().join(", "),
        };
        if title.chars().count() > 100 {
            title = title.chars().take(99).chain(['…']).collect();
        }
        title[..1].make_ascii_uppercase();
        Ok(Prepared::new(Access::Nothing, title, Use { app, steps }))
    }
}

/// A step in a few words, such as `press w`.
fn describe(step: &Step) -> String {
    let short = |text: &Option<String>| -> String {
        let text = text.as_deref().unwrap_or_default().replace('\n', " ");
        match text.chars().count() {
            0..=30 => text,
            _ => text.chars().take(29).chain(['…']).collect(),
        }
    };
    let (target, value) = (short(&step.target), short(&step.value));
    let text = match step.action {
        Do::Click => format!("click {target}"),
        Do::DoubleClick => format!("double-click {target}"),
        Do::RightClick => format!("right-click {target}"),
        Do::Type => format!("type {value}"),
        Do::Press => format!("press {value}"),
        Do::Move => format!("move to {target}"),
        Do::Drag => format!("drag {target} to {value}"),
        Do::Scroll => format!("scroll {value}"),
        Do::Wait => "wait".into(),
        Do::Zoom => format!("zoom to {target}"),
        Do::RunJs => format!("run {value}"),
        Do::Resize => format!("resize to {value}"),
        Do::Reload => "reload".into(),
        Do::Close => "close".into(),
    };
    match step.real {
        true => format!("{} with your mouse and keyboard", text.trim_end()),
        false => text.trim_end().into(),
    }
}

#[async_trait]
impl Action for Use {
    async fn run(self: Box<Self>, context: &ToolContext, running: Running) -> ToolOutput {
        tokio::select! {
            () = running.cancel.cancelled() => ToolOutput::error("The user stopped this."),
            output = self.go(context) => output.unwrap_or_else(ToolOutput::error),
        }
    }
}

impl Use {
    async fn go(&self, context: &ToolContext) -> Result<ToolOutput, String> {
        let mut state = context.apps.0.lock().await;
        let index = match self.app {
            Some(id) => state.open.iter().position(|open| open.id == id),
            None => state.open.len().checked_sub(1),
        };
        let Some(index) = index else {
            let open = state.open.iter();
            let open: Vec<_> = open
                .map(|open| format!("{}: {}", open.id, open.name))
                .collect();
            return Err(match open.is_empty() {
                true => "No app is open. Open one with open_app first.".into(),
                false => format!("There is no such app. Open are: {}.", open.join(", ")),
            });
        };
        if (self.steps.iter()).any(|step| matches!(step.action, Do::Close | Do::Reload)) {
            state.open[index].guard()?;
        }
        let mut text = String::new();
        let mut failed = false;
        for (number, step) in (1..).zip(&self.steps) {
            if step.action == Do::Close {
                state.open.remove(index).close(context).await;
                text.push_str(&format!("{number}. Closed the app."));
                return Ok(ToolOutput::ok(text));
            }
            let result = state.open[index].app.step(step).await;
            failed = result.is_err();
            let result = match result {
                Ok(note) => note.unwrap_or_else(|| "done".into()),
                Err(error) => format!("FAILED: {error}"),
            };
            text.push_str(&format!("{number}. {}: {result}\n", describe(step)));
            if failed {
                if number < self.steps.len() {
                    text.push_str("The steps after this one were not taken.\n");
                }
                break;
            }
        }
        let opened = &mut state.open[index];
        let mut output = look(opened, context, text).await?;
        output.is_error = failed;
        Ok(output)
    }
}

/// Puts together what the model gets to know about an app.
async fn look(
    opened: &mut Opened,
    context: &ToolContext,
    mut text: String,
) -> Result<ToolOutput, String> {
    let max = context.result_limit(MAX_LOOK_BYTES);
    let sees = context.sees.load(Ordering::Relaxed);
    let look = opened.app.look(max / 2, sees).await?;
    if !text.is_empty() {
        text = format!("{}\n\n", text.trim_end());
    }
    match look.messages.is_empty() {
        true if opened.server.is_some() || look.picture.is_some() => {
            text.push_str("There were no errors or other messages.\n\n");
        }
        true => {}
        false => {
            let messages = clip(&look.messages.join("\n- "), max / 3);
            text.push_str(&format!("Messages:\n- {messages}\n\n"));
        }
    }
    if let Some(server) = &opened.server
        && let Ok((printed, Some(end))) = context.background.peek(server.id)
    {
        let printed = clip(printed.trim(), MAX_LOG_BYTES);
        text.push_str(&format!("The server has ended ({end}):\n{printed}\n\n"));
    }
    text.push_str(&look.text);
    if let Some(picture) = &look.picture {
        let is_empty = look.draws && picture.only_colour().is_some();
        // Who sees the picture needs no words for it, unless there is nothing on it.
        if !sees || is_empty {
            text.push_str(&format!("\n\nThe picture: {}", picture.describe()));
        }
        if is_empty {
            text.push_str(" Nothing seems to be drawn.");
        }
    }
    Ok(ToolOutput {
        text: text.trim_end().into(),
        image: look.image,
        is_error: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Project;

    fn prepare(project: &Project, input: Value) -> Result<Prepared, String> {
        OpenApp::new(None).prepare(input, &project.context)
    }

    #[test]
    fn what_an_app_may_touch_is_known_before_it_opens() {
        let project = Project::new(&[("web/index.html", "hi"), ("a b.html", "hi")]);
        let access = |input: Value| prepare(&project, input).map(|prepared| prepared.access);
        let page = project.context.root.join("web").join("index.html");
        assert_eq!(
            access(json!({"address": "web"})),
            Ok(Access::Read(page.clone()))
        );
        let with_query = json!({"address": "web/index.html?level=2"});
        assert_eq!(access(with_query), Ok(Access::Read(page)));
        let url = Url::from_file_path(project.context.root.join("a b.html")).unwrap();
        assert!(matches!(
            access(json!({"address": url.as_str()})),
            Ok(Access::Read(_))
        ));
        let site = |text: &str| Ok(Access::Fetch(text.into()));
        assert_eq!(
            access(json!({"address": "localhost:5173/x"})),
            site("localhost:5173")
        );
        assert_eq!(
            access(json!({"address": "https://example.com"})),
            site("example.com")
        );
        let server = json!({"address": "http://localhost:1", "command": "npm run dev"});
        assert_eq!(access(server), Ok(Access::Shell("npm run dev".into())));

        for wrong in [
            json!({}),
            json!({"command": "npm run dev"}),
            json!({"address": "missing.html"}),
            json!({"address": "https://example.com", "command": "x"}),
            json!({"address": "web", "command": "x"}),
            json!({"kind": "terminal", "address": "web"}),
        ] {
            assert!(access(wrong.clone()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn a_step_with_the_mouse_of_the_person_says_so() {
        let steps = json!({"steps": [
            {"action": "press", "value": "Ctrl+A", "real": true},
            {"action": "click", "target": "5,6"},
        ]});
        let project = Project::new(&[]);
        let prepared = UseApp.prepare(steps, &project.context).unwrap();
        assert_eq!(
            prepared.title,
            "Press Ctrl+A with your mouse and keyboard, click 5,6"
        );
    }

    #[test]
    fn the_address_is_found_in_what_a_server_prints() {
        let vite = "\n  VITE v7  ready\n\n  \u{1b}[32m➜\u{1b}[39m  Local:   \
                    \u{1b}[36mhttp://localhost:\u{1b}[1m5173\u{1b}[22m/\u{1b}[39m\n  Network: use --host";
        let found = |text: &str| find_address(text).map(|url| url.to_string());
        assert_eq!(found(vite).as_deref(), Some("http://localhost:5173/"));
        let python = "Serving HTTP on 0.0.0.0 port 8000 (http://0.0.0.0:8000/) ...";
        assert_eq!(found(python).as_deref(), Some("http://localhost:8000/"));
        let other = "Docs: https://vite.dev. Listening on http://127.0.0.1:3000.";
        assert_eq!(found(other).as_deref(), Some("http://127.0.0.1:3000/"));
        assert_eq!(found("https://vite.dev"), None);
    }

    #[tokio::test]
    async fn a_window_that_the_person_may_use_is_not_closed_unasked() {
        struct Still;
        #[async_trait]
        impl App for Still {
            async fn step(&mut self, _: &Step) -> Result<Option<String>, String> {
                Ok(None)
            }
            async fn look(&mut self, _: usize, _: bool) -> Result<Look, String> {
                Ok(Look::default())
            }
        }
        let project = Project::new(&[]);
        let open = |id, is_window| Opened {
            id,
            name: id.to_string(),
            app: Box::new(Still),
            server: None,
            is_window,
            is_left: false,
        };
        let apps = &project.context.apps;
        apps.0
            .lock()
            .await
            .open
            .extend([open(1, true), open(2, false)]);
        let close = |app: usize| json!({"app": app, "steps": [{"action": "close"}]});
        project.context.leave_apps_open().await;
        let refused = project.call(&UseApp, close(1)).await;
        assert!(refused.is_error && refused.text.contains("may be using it"));
        // The person sees no page that only the model has open.
        assert!(!project.call(&UseApp, close(2)).await.is_error);
        assert!(!project.call(&UseApp, close(1)).await.is_error);
        assert!(apps.0.lock().await.open.is_empty());
    }

    #[test]
    fn steps_are_shown_in_words() {
        let project = Project::new(&[]);
        let steps = json!({"steps": [
            {"action": "click", "target": 12},
            {"action": "press", "key": "w", "seconds": 1},
        ]});
        let prepared = UseApp.prepare(steps, &project.context).unwrap();
        assert_eq!(prepared.title, "Click 12, press w");
        assert!(
            UseApp
                .prepare(json!({"steps": [{"action": "fly"}]}), &project.context)
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_page_with_its_server_is_opened_used_and_closed() {
        let python = std::process::Command::new("python3")
            .arg("--version")
            .output();
        if pony_apps::find_browser().is_none() || cfg!(windows) || python.is_err() {
            return;
        }
        let page = "<title>Counter</title><button onclick='n.textContent++'>Add</button>\
                    <p id=n>1</p><script type=module src=a.js></script>";
        let project = Project::new(&[("index.html", page), ("a.js", "console.error('oh')")]);
        let command = "python3 -u -m http.server 0 --bind 127.0.0.1";
        let open = json!({"command": command, "kind": "web"});
        let opened = project.call(&OpenApp::new(None), open.clone()).await;
        assert!(!opened.is_error, "{}", opened.text);
        assert!(opened.text.contains("Opened as app 1"), "{}", opened.text);
        assert!(opened.text.contains("error: oh") && opened.text.contains("The picture:"));

        let steps = json!({"steps": [
            {"action": "click", "target": "Add"}, {"action": "click", "target": "Remove"},
            {"action": "click", "target": "Add"},
        ]});
        let used = project.call(&UseApp, steps).await;
        assert!(used.is_error && used.image.is_none(), "{}", used.text);
        assert!(
            used.text.contains("steps after this one were not taken"),
            "{}",
            used.text
        );
        assert!(
            used.text.contains("no errors") && used.text.contains("\n2"),
            "{}",
            used.text
        );
        project.context.show_images(true);
        let seen = project.call(&UseApp, json!({"steps": []})).await;
        assert!(seen.image.is_some() && !seen.text.contains("The picture:"));

        // The same command again takes the place of the first one.
        let again = project.call(&OpenApp::new(None), open).await;
        assert!(again.text.contains("app 2"), "{}", again.text);
        let first = project.call(&UseApp, json!({"steps": [], "app": 1})).await;
        assert!(
            first.text.contains("Open are: 2: python3"),
            "{}",
            first.text
        );
        project
            .call(&UseApp, json!({"steps": [{"action": "close"}]}))
            .await;
        let jobs = project.context.background.list();
        assert!(jobs.iter().all(|job| job.end.is_some()));
        assert!(project.context.background.take_ended().is_empty());

        let broken = json!({"command": "echo no such script; exit 1", "kind": "web"});
        let broken = project.call(&OpenApp::new(None), broken).await;
        assert!(
            broken.is_error && broken.text.contains("no such script"),
            "{}",
            broken.text
        );
    }
}

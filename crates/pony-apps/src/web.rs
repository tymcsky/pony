//! A page in a browser.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::model::ImageData;
use serde_json::{Value, json};
use tokio::{
    sync::{mpsc::UnboundedReceiver, watch},
    task::JoinHandle,
    time::{Instant, sleep, timeout},
};

use crate::{
    App, Do, Look, Picture, Step,
    browser::{Browser, Caller, Event, TIMED_OUT},
    clicks::Clicks,
    keys::{Chord, Key},
    parse_point, parse_size, start,
};

const LOOK: &str = include_str!("web/look.js");
/// Runs in the page before its own scripts.
const MOUSE: &str = include_str!("web/mouse.js");
/// Pony's own scripts run apart from the page, so neither can break the other.
const WORLD: &str = "pony";
const LOAD_TIME: Duration = Duration::from_secs(20);
/// How long a page may go on changing before it is looked at anyway.
const SETTLE_TIME: Duration = Duration::from_millis(2500);
/// How long a new page may take to draw.
const FRAMES_TIME: Duration = Duration::from_secs(3);
const LOOK_TIME: Duration = Duration::from_secs(8);
const SCRIPT_TIME: Duration = Duration::from_secs(20);
/// A picture of a 3D page can take a while, because the processor draws it.
const PICTURE_TIME: Duration = Duration::from_secs(30);
/// How many different messages are kept between two looks, and how long each can be.
const MAX_MESSAGES: usize = 25;
const MAX_MESSAGE_BYTES: usize = 700;
const MAX_VALUE_BYTES: usize = 4_000;
const SMALL_PICTURE: usize = 240;

type MayRead = Box<dyn Fn(&str) -> bool + Send + Sync>;

pub struct PageOptions {
    pub address: String,
    pub size: (u32, u32),
    /// A site on the internet that the user allowed, such as `example.com`.
    pub site: Option<String>,
    /// Whether the page may load a file, given as an address that begins with `file:`.
    pub may_read: MayRead,
    /// The project folder, to shorten the names of files in messages.
    pub root: PathBuf,
}

pub struct Page {
    browser: Browser,
    caller: Caller,
    state: Arc<Mutex<State>>,
    loads: watch::Receiver<u64>,
    listener: JoinHandle<()>,
    frame: String,
    /// Where the mouse is.
    mouse: (f64, f64),
    before: Option<Picture>,
    clicks: Clicks,
}

#[derive(Default)]
struct State {
    /// Each message, and how often it came.
    messages: Vec<(String, usize)>,
    left_out: usize,
    /// The address of each request that is not finished.
    requests: HashMap<String, String>,
    root: String,
}

impl State {
    fn add(&mut self, message: &str) {
        let mut message = message.replace(&self.root, "");
        if message.len() > MAX_MESSAGE_BYTES {
            message = format!("{}…", start(&message, MAX_MESSAGE_BYTES));
        }
        if let Some(known) = self.messages.iter_mut().find(|known| known.0 == message) {
            known.1 += 1;
        } else if self.messages.len() < MAX_MESSAGES {
            self.messages.push((message, 1));
        } else {
            self.left_out += 1;
        }
    }

    fn take(&mut self) -> Vec<String> {
        let messages = std::mem::take(&mut self.messages).into_iter();
        let mut messages: Vec<_> = messages
            .map(|(text, count)| match count {
                1 => text,
                count => format!("{text} ({count} times)"),
            })
            .collect();
        // Errors first.
        messages.sort_by_key(|text| !text.starts_with("error"));
        match std::mem::take(&mut self.left_out) {
            0 => {}
            count => messages.push(format!("({count} more messages)")),
        }
        messages
    }
}

impl Page {
    pub async fn open(options: PageOptions) -> Result<Self, String> {
        let (browser, events) = Browser::start(options.size, options.site).await?;
        let caller = browser.caller.clone();
        let (loaded, loads) = watch::channel(0);
        let root = options.root.to_string_lossy().replace('\\', "/");
        let slash = if root.starts_with('/') { "" } else { "/" };
        let state = Arc::new(Mutex::new(State {
            root: format!("file://{slash}{root}/").replace(' ', "%20"),
            ..State::default()
        }));
        let listener = tokio::spawn(listen(
            events,
            caller.clone(),
            state.clone(),
            loaded,
            options.may_read,
        ));
        let files = json!({"patterns": [{"urlPattern": "file://*"}]});
        for (method, params) in [
            ("Page.enable", json!({})),
            ("Runtime.enable", json!({})),
            ("Log.enable", json!({})),
            ("Network.enable", json!({})),
            ("Inspector.enable", json!({})),
            ("Fetch.enable", files),
            // Otherwise some pages stop, because the person looks at something else.
            (
                "Emulation.setFocusEmulationEnabled",
                json!({"enabled": true}),
            ),
            (
                "Page.addScriptToEvaluateOnNewDocument",
                json!({"source": MOUSE}),
            ),
        ] {
            caller.call(method, params).await?;
        }
        let deny = json!({"behavior": "deny"});
        let _ = caller.call("Browser.setDownloadBehavior", deny).await;
        let tree = caller.call("Page.getFrameTree", json!({})).await?;
        let frame = tree["frameTree"]["frame"]["id"].as_str();
        let mut page = Page {
            frame: frame.unwrap_or_default().into(),
            browser,
            caller,
            state,
            loads,
            listener,
            mouse: (0.0, 0.0),
            before: None,
            clicks: Clicks::default(),
        };
        page.resize(options.size).await?;
        let go = json!({"url": options.address});
        page.load("Page.navigate", go).await?;
        Ok(page)
    }

    async fn resize(&mut self, (width, height): (u32, u32)) -> Result<(), String> {
        let size = json!({
            "width": width, "height": height, "deviceScaleFactor": 1, "mobile": false,
        });
        let method = "Emulation.setDeviceMetricsOverride";
        self.caller.call(method, size).await.map(drop)
    }

    /// Goes to a page and waits until it is there.
    async fn load(&mut self, method: &str, params: Value) -> Result<(), String> {
        self.loads.borrow_and_update();
        let answer = self.caller.call_for(method, params, LOAD_TIME).await;
        match answer {
            Ok(answer) => {
                if let Some(error) = answer["errorText"].as_str() {
                    return Err(format!("The page could not be opened: {error}."));
                }
            }
            Err(error) if error == TIMED_OUT => {}
            Err(error) => return Err(error),
        }
        if timeout(LOAD_TIME, self.loads.changed()).await.is_err() {
            let message = "warning: the page was still loading after 20 seconds";
            self.state.lock().unwrap().add(message);
        }
        self.settle().await;
        self.wait_for_frames().await;
        Ok(())
    }

    /// Waits until a new page has drawn something. On a slow computer, a game can take a while for
    /// that. If it does not draw in time, the picture shows what there is.
    async fn wait_for_frames(&self) {
        // What is drawn in the first frame is only there for sure in the second one.
        let frames = "new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))\
                      .then(() => 0)";
        let request = json!({"expression": frames, "awaitPromise": true});
        let _ = self
            .caller
            .call_for("Runtime.evaluate", request, FRAMES_TIME)
            .await;
    }

    /// Waits until the page stops changing, or for a moment if it never does, as in a game.
    async fn settle(&self) {
        let started = Instant::now();
        let mut last = Value::Null;
        sleep(Duration::from_millis(120)).await;
        while started.elapsed() < SETTLE_TIME {
            let size = "[document.readyState, document.body ? document.body.innerHTML.length : 0, \
                        performance.getEntriesByType('resource').length].join()";
            let request = json!({"expression": size, "returnByValue": true});
            let limit = Duration::from_secs(2);
            let Ok(now) = self
                .caller
                .call_for("Runtime.evaluate", request, limit)
                .await
            else {
                return;
            };
            if now["result"]["value"] == last {
                return;
            }
            last = now["result"]["value"].clone();
            sleep(Duration::from_millis(200)).await;
        }
    }

    /// Calls one of Pony's own functions in the page.
    async fn own(&self, expression: &str) -> Result<Value, String> {
        // The world is a new one after each load, so make sure that the functions are there.
        let world = json!({"frameId": self.frame, "worldName": WORLD});
        let world = self
            .caller
            .call_for("Page.createIsolatedWorld", world, LOOK_TIME)
            .await?;
        let expression = format!("{LOOK}\n{expression}");
        let request = json!({
            "expression": expression,
            "contextId": world["executionContextId"],
            "returnByValue": true,
        });
        let answer = self
            .caller
            .call_for("Runtime.evaluate", request, LOOK_TIME)
            .await?;
        match answer["exceptionDetails"].is_object() {
            true => Err(format!("The page cannot be read: {}", exception(&answer))),
            false => Ok(answer["result"]["value"].clone()),
        }
    }

    async fn find(&self, target: &str) -> Result<(f64, f64, Option<String>), String> {
        if let Some((x, y)) = parse_point(target) {
            return Ok((x, y, None));
        }
        let place = self.own(&format!("pony.place({})", json!(target))).await?;
        if let Some(error) = place["error"].as_str() {
            return Err(error.into());
        }
        let what = place["what"].as_str().unwrap_or_default();
        let mut note = what.to_owned();
        if let Some(count @ 2..) = place["count"].as_u64() {
            note.push_str(&format!(", the first of {count} that fit"));
        }
        if place["disabled"] == true {
            note.push_str(". It is disabled, so a click does nothing");
        }
        if let Some(cover) = place["cover"].as_str() {
            note.push_str(&format!(
                ". But {cover} lies on top of it there, and gets the click instead"
            ));
        }
        let number = |name: &str| place[name].as_f64().unwrap_or_default();
        Ok((number("x"), number("y"), Some(note)))
    }

    async fn mouse(&self, kind: &str, button: &str, count: u32) -> Result<(), String> {
        let (x, y) = self.mouse;
        let held = match (kind, button) {
            ("mouseReleased", _) | (_, "none") => 0,
            (_, "right") => 2,
            _ => 1,
        };
        let event = json!({
            "type": kind, "x": x, "y": y, "button": button, "buttons": held,
            "clickCount": count,
        });
        self.caller.input("Input.dispatchMouseEvent", event).await
    }

    /// Moves in small steps, as a hand does.
    async fn glide(&mut self, to: (f64, f64), button: &str) -> Result<(), String> {
        const PARTS: u32 = 8;
        let from = self.mouse;
        for part in 1..=PARTS {
            let share = f64::from(part) / f64::from(PARTS);
            self.mouse.0 = from.0 + (to.0 - from.0) * share;
            self.mouse.1 = from.1 + (to.1 - from.1) * share;
            self.mouse("mouseMoved", button, 0).await?;
        }
        Ok(())
    }

    async fn click(
        &mut self,
        step: &Step,
        button: &str,
        times: u32,
    ) -> Result<Option<String>, String> {
        let (x, y, note) = self.find(step.target()?).await?;
        self.mouse = (x, y);
        self.mouse("mouseMoved", "none", 0).await?;
        for count in 1..=times {
            self.mouse("mousePressed", button, count).await?;
            if step.seconds.is_some() {
                sleep(step.seconds(0.0)).await;
            }
            self.mouse("mouseReleased", button, count).await?;
        }
        Ok(note)
    }

    async fn type_text(&mut self, step: &Step) -> Result<Option<String>, String> {
        let text = step.value.as_deref().unwrap_or_default();
        let mut note = None;
        if let Some(target) = &step.target {
            if parse_point(target).is_some() {
                self.click(step, "left", 1).await?;
            } else {
                let focus = format!("pony.focus({}, {})", json!(target), json!(text));
                let focus = self.own(&focus).await?;
                if let Some(error) = focus["error"].as_str() {
                    return Err(error.into());
                }
                note = focus["what"].as_str().map(str::to_owned);
                if focus["done"] == true {
                    return Ok(note);
                }
                if text.is_empty() {
                    self.press(&Chord::parse("Delete")?, Duration::ZERO).await?;
                }
            }
        }
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.press(&Chord::parse("Enter")?, Duration::ZERO).await?;
            }
            // Pages that look at single keys get them. Long texts go in at once.
            if line.chars().count() <= 60 && line.is_ascii() {
                for c in line.chars() {
                    self.press(&Chord::parse(&c.to_string())?, Duration::ZERO)
                        .await?;
                }
            } else {
                let insert = json!({"text": line});
                self.caller.input("Input.insertText", insert).await?;
            }
        }
        Ok(note)
    }

    async fn press(&self, chord: &Chord, hold: Duration) -> Result<(), String> {
        let flags = [chord.alt, chord.ctrl, chord.meta, chord.shift];
        let modifiers: u32 = (0..4).map(|bit| u32::from(flags[bit]) << bit).sum();
        let shortcut = chord.alt || chord.ctrl || chord.meta;
        let event = |key: Key, kind: &str| {
            let (name, text) = match key {
                Key::Char(c) if chord.shift => {
                    let c = c.to_uppercase().to_string();
                    (c.clone(), c)
                }
                Key::Char(c) => (c.to_string(), c.to_string()),
                Key::Named(named) => {
                    let text = matches!(named.key, "Enter" | " ");
                    (
                        named.key.into(),
                        if text {
                            named.sequence.into()
                        } else {
                            String::new()
                        },
                    )
                }
            };
            let mut event = json!({
                "type": kind, "modifiers": modifiers, "key": name, "code": key.code(),
                "windowsVirtualKeyCode": key.number(),
            });
            if kind == "keyDown" {
                match text.is_empty() || shortcut {
                    true => event["type"] = "rawKeyDown".into(),
                    false => event["text"] = text.into(),
                }
                // A browser only edits text on such keys if it is told what they mean.
                if chord.ctrl || chord.meta {
                    let command = match key {
                        Key::Char('a' | 'A') => "selectAll",
                        Key::Char('c' | 'C') => "copy",
                        Key::Char('v' | 'V') => "paste",
                        Key::Char('x' | 'X') => "cut",
                        Key::Char('z' | 'Z') => "undo",
                        _ => return event,
                    };
                    event["commands"] = json!([command]);
                }
            }
            event
        };
        for key in &chord.keys {
            let down = event(*key, "keyDown");
            self.caller.input("Input.dispatchKeyEvent", down).await?;
        }
        sleep(hold).await;
        for key in chord.keys.iter().rev() {
            let up = event(*key, "keyUp");
            self.caller.input("Input.dispatchKeyEvent", up).await?;
        }
        Ok(())
    }

    async fn run_js(&self, script: &str) -> Result<Option<String>, String> {
        let request = json!({
            "expression": script,
            "awaitPromise": true,
            "replMode": true,
            "userGesture": true,
            "returnByValue": true,
        });
        let answer = self
            .caller
            .call_for("Runtime.evaluate", request, SCRIPT_TIME)
            .await?;
        if answer["exceptionDetails"].is_object() {
            return Err(format!("The script failed: {}", exception(&answer)));
        }
        let result = &answer["result"];
        let value = match (&result["value"], result["unserializableValue"].as_str()) {
            (_, Some(text)) => text.into(),
            (Value::Null, _) if result["type"] == "undefined" => "undefined".into(),
            (value, _) => value.to_string(),
        };
        let short = start(&value, MAX_VALUE_BYTES);
        let more = if short.len() < value.len() { "…" } else { "" };
        Ok(Some(format!("returned {short}{more}")))
    }

    async fn picture(&self, format: &str) -> Result<String, String> {
        let request = json!({"format": format, "quality": 80, "optimizeForSpeed": true});
        let request = match format {
            "png" => json!({"format": "png", "optimizeForSpeed": true}),
            _ => request,
        };
        let method = "Page.captureScreenshot";
        let mut answer = self.caller.call_for(method, request, PICTURE_TIME).await?;
        match answer["data"].take() {
            Value::String(data) => Ok(data),
            _ => Err("The browser sent no picture.".into()),
        }
    }
}

#[async_trait]
impl App for Page {
    async fn step(&mut self, step: &Step) -> Result<Option<String>, String> {
        let before = *self.loads.borrow_and_update();
        let note = match step.action {
            Do::Click => self.click(step, "left", 1).await?,
            Do::DoubleClick => self.click(step, "left", 2).await?,
            Do::RightClick => self.click(step, "right", 1).await?,
            Do::Type => self.type_text(step).await?,
            Do::Press => {
                if step.target.is_some() {
                    self.own(&format!("pony.focus({}, '')", json!(step.target)))
                        .await?;
                }
                let chord = Chord::parse(step.value()?)?;
                self.press(&chord, step.seconds(0.05)).await?;
                None
            }
            Do::Move => {
                let (x, y, note) = self.find(step.target()?).await?;
                self.glide((x, y), "none").await?;
                note
            }
            Do::Drag => {
                let (x, y, note) = self.find(step.target()?).await?;
                let to = self.find(step.value()?).await?;
                self.mouse = (x, y);
                self.mouse("mouseMoved", "none", 0).await?;
                self.mouse("mousePressed", "left", 1).await?;
                self.glide((to.0, to.1), "left").await?;
                self.mouse("mouseReleased", "left", 1).await?;
                note
            }
            Do::Scroll => {
                if let Some(target) = &step.target {
                    let (x, y, _) = self.find(target).await?;
                    self.mouse = (x, y);
                }
                let distance = match step.value.as_deref().unwrap_or("down").trim() {
                    "down" => 600.0,
                    "up" => -600.0,
                    other => other
                        .parse::<f64>()
                        .map_err(|_| "Scroll by up, down or a number of pixels.")?,
                };
                let wheel = json!({
                    "type": "mouseWheel", "x": self.mouse.0, "y": self.mouse.1,
                    "deltaX": 0, "deltaY": distance,
                });
                self.caller.input("Input.dispatchMouseEvent", wheel).await?;
                None
            }
            Do::Wait => {
                sleep(step.seconds(1.0)).await;
                None
            }
            Do::Zoom => {
                let (x, y, note) = self.find(step.target()?).await?;
                self.clicks.zoom_to((x, y));
                note
            }
            Do::RunJs => self.run_js(step.value()?).await?,
            Do::Resize => {
                self.resize(parse_size(step.value()?)?).await?;
                None
            }
            Do::Reload => {
                // A script or a style may have changed.
                let fresh = json!({"ignoreCache": true});
                self.load("Page.reload", fresh).await?;
                self.before = None;
                return Ok(None);
            }
            Do::Close => None,
        };
        self.clicks.add(step);
        // A click can lead to another page.
        sleep(Duration::from_millis(60)).await;
        if *self.loads.borrow() != before {
            self.settle().await;
        }
        Ok(note)
    }

    async fn look(&mut self, max: usize, with_image: bool) -> Result<Look, String> {
        if self.browser.has_ended() {
            return Err("The browser has ended. Open the page again.".into());
        }
        self.settle().await;
        let facts = match self.own(&format!("pony.look({max})")).await {
            Ok(facts) => facts,
            Err(error) => {
                let mut messages = self.state.lock().unwrap().take();
                messages.insert(0, format!("error: {error}"));
                return Ok(Look {
                    messages,
                    ..Look::default()
                });
            }
        };
        let mut text = describe(&facts);
        let mut look = Look {
            draws: facts["canvas"] == true,
            ..Look::default()
        };
        let mut marked = None;
        match self.picture("png").await {
            Ok(data) => {
                let bytes = BASE64_STANDARD.decode(data).map_err(|e| e.to_string())?;
                let mut whole = Picture::from_png(&bytes)?;
                let picture = whole.shrink(SMALL_PICTURE);
                let changed = self.before.as_ref().and_then(|b| picture.changed(b));
                if let Some(changed) = changed {
                    text.push_str(&format!(
                        "\nSince the last look, {} of the picture changed.",
                        percent(changed)
                    ));
                }
                let shown = with_image.then_some(&mut whole);
                if let Some(clicks) = self.clicks.show(shown, changed) {
                    text.push('\n');
                    text.push_str(&clicks);
                    marked = Some(whole);
                }
                self.before = Some(picture.clone());
                look.picture = Some(picture);
            }
            Err(error) => text.push_str(&format!("\nThere is no picture: {error}")),
        }
        if with_image && look.picture.is_some() {
            let (kind, data) = match marked {
                Some(picture) => ("png", BASE64_STANDARD.encode(picture.to_png()?)),
                None => ("jpeg", self.picture("jpeg").await?),
            };
            look.image = Some(ImageData {
                media_type: format!("image/{kind}"),
                data,
            });
        }
        look.text = text;
        look.messages = self.state.lock().unwrap().take();
        Ok(look)
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        self.listener.abort();
    }
}

pub(crate) fn percent(share: f64) -> String {
    match share {
        0.0 => "nothing".into(),
        0.0..1.0 => "less than 1%".into(),
        share => format!("{share:.0}%"),
    }
}

fn describe(facts: &Value) -> String {
    let number = |name: &str| facts[name].as_i64().unwrap_or_default();
    let text = |name: &str| facts[name].as_str().unwrap_or_default();
    let mut page = format!(
        "Page {:?} at {}\nWindow: {}x{}",
        text("title"),
        text("url"),
        number("width"),
        number("height")
    );
    if number("pageHeight") > number("height") + 1 {
        page.push_str(&format!(
            ", scrolled to {} of {}",
            number("scroll"),
            number("pageHeight") - number("height")
        ));
    }
    if number("pageWidth") > number("width") + 1 {
        page.push_str(&format!(
            "\nThe content is {} wide, which is wider than the window. {} sticks out the most.",
            number("pageWidth"),
            text("widest")
        ));
    }
    if facts["locked"] == true {
        page.push_str("\nThe page has caught the mouse.");
    }
    page.push_str("\n\n");
    let lines = facts["lines"].as_array().into_iter().flatten();
    let lines: Vec<_> = lines.filter_map(Value::as_str).collect();
    match lines.is_empty() {
        true => page.push_str("(The page shows no text and nothing to click.)"),
        false => page.push_str(&lines.join("\n")),
    }
    if facts["full"] == true {
        page.push_str("\n(There is more on the page. Use run_js to read a certain part.)");
    }
    page
}

/// The text of an error in a script.
fn exception(answer: &Value) -> String {
    let details = &answer["exceptionDetails"];
    let exception = &details["exception"];
    let text = exception["description"].as_str();
    let text = text.or(exception["value"].as_str());
    let text = text.or(details["text"].as_str()).unwrap_or("an error");
    // The rest of the stack rarely helps.
    let lines: Vec<_> = text.lines().take(4).map(str::trim_end).collect();
    lines.join("\n")
}

/// Follows what the browser reports.
async fn listen(
    mut events: UnboundedReceiver<Event>,
    caller: Caller,
    state: Arc<Mutex<State>>,
    loaded: watch::Sender<u64>,
    may_read: MayRead,
) {
    while let Some(Event { method, params }) = events.recv().await {
        let add = |message: &str| state.lock().unwrap().add(message);
        match method.as_str() {
            "Page.loadEventFired" => loaded.send_modify(|count| *count += 1),
            "Runtime.exceptionThrown" => {
                let details = &params["exceptionDetails"];
                let mut text = exception(&params);
                // A mistake in the syntax has no stack.
                if !text.contains("\n    at ") {
                    text.push_str(&place(&details["url"], details));
                }
                add(&format!("error: {text}"));
            }
            "Runtime.consoleAPICalled" => add(&console(&params)),
            "Log.entryAdded" => {
                let entry = &params["entry"];
                let level = entry["level"].as_str().unwrap_or_default();
                let text = entry["text"].as_str().unwrap_or_default();
                // Every page without an icon has this one.
                let address = entry["url"].as_str().unwrap_or_default();
                let refused = text.contains("ERR_TUNNEL_CONNECTION_FAILED");
                // Taking a picture causes this one, not the page.
                let is_ours = text.contains("GPU stall due to ReadPixels");
                let is_noise = address.ends_with("/favicon.ico") || level == "verbose" || is_ours;
                if !is_noise && !refused {
                    add(&format!("{level}: {text}{}", place(&entry["url"], entry)));
                }
            }
            "Network.requestWillBeSent" => {
                let id = params["requestId"].as_str().unwrap_or_default();
                let url = params["request"]["url"].as_str().unwrap_or_default();
                let mut state = state.lock().unwrap();
                state.requests.insert(id.into(), url.into());
            }
            "Network.loadingFinished" => {
                let id = params["requestId"].as_str().unwrap_or_default();
                state.lock().unwrap().requests.remove(id);
            }
            "Network.loadingFailed" => {
                let id = params["requestId"].as_str().unwrap_or_default();
                let mut state = state.lock().unwrap();
                let url = state.requests.remove(id).unwrap_or_default();
                let error = params["errorText"].as_str().unwrap_or_default();
                // Other failures are in the log already.
                if error.contains("ERR_TUNNEL_CONNECTION_FAILED") {
                    state.add(&format!(
                        "error: {url} was not loaded. Pages opened here reach only this computer \
                         and the usual sites for libraries, such as cdn.jsdelivr.net and unpkg.com"
                    ));
                }
            }
            "Fetch.requestPaused" => {
                let id = &params["requestId"];
                let url = params["request"]["url"].as_str().unwrap_or_default();
                if may_read(url) {
                    drop(caller.start("Fetch.continueRequest", json!({"requestId": id})));
                } else {
                    add(&format!(
                        "error: the page may not load {url}, which is not in the project"
                    ));
                    let fail = json!({"requestId": id, "errorReason": "AccessDenied"});
                    drop(caller.start("Fetch.failRequest", fail));
                }
            }
            "Page.javascriptDialogOpening" => {
                let kind = params["type"].as_str().unwrap_or_default();
                let text = params["message"].as_str().unwrap_or_default();
                if kind != "beforeunload" {
                    add(&format!(
                        "dialog: {kind} {text:?}, which was answered with OK"
                    ));
                }
                let answer = json!({
                    "accept": true, "promptText": params["defaultPrompt"],
                });
                drop(caller.start("Page.handleJavaScriptDialog", answer));
            }
            "Page.windowOpen" => {
                let url = params["url"].as_str().unwrap_or_default();
                add(&format!(
                    "note: the page opened {url} in another tab, which is not shown here"
                ));
            }
            "Inspector.targetCrashed" => {
                add("error: the page crashed, maybe because it used too much memory");
            }
            _ => {}
        }
    }
}

/// Where in the code something happened.
fn place(url: &Value, at: &Value) -> String {
    match (url.as_str(), at["lineNumber"].as_u64()) {
        (None | Some(""), _) => String::new(),
        (Some(url), Some(line)) => format!(" ({url}:{})", line + 1),
        (Some(url), None) => format!(" ({url})"),
    }
}

fn console(params: &Value) -> String {
    let kind = params["type"].as_str().unwrap_or("log");
    let level = match kind {
        "error" | "assert" => "error",
        "warning" => "warning",
        _ => "log",
    };
    let parts = params["args"].as_array().into_iter().flatten().map(|arg| {
        let preview = arg["preview"]["properties"].as_array().map(|properties| {
            let properties = properties.iter().map(|property| {
                let text = |name: &str| property[name].as_str().unwrap_or_default().to_owned();
                format!("{}: {}", text("name"), text("value"))
            });
            format!("{{{}}}", properties.collect::<Vec<_>>().join(", "))
        });
        match (&arg["value"], arg["description"].as_str()) {
            (Value::String(text), _) => text.clone(),
            (Value::Null, Some(text)) if arg["subtype"] == "error" => {
                text.lines().take(4).collect::<Vec<_>>().join("\n")
            }
            (Value::Null, Some(text)) => preview.unwrap_or_else(|| text.into()),
            (value, _) => value.to_string(),
        }
    });
    let text = parts.collect::<Vec<_>>().join(" ");
    let frame = &params["stackTrace"]["callFrames"][0];
    let place = match level {
        "log" => String::new(),
        _ => place(&frame["url"], frame),
    };
    format!("{level}: {text}{place}")
}

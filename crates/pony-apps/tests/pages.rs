//! Opens real pages. These tests do nothing on a computer without a browser.

use std::{path::Path, time::Duration};

use base64::{Engine, prelude::BASE64_STANDARD};
use pony_apps::{App, Look, Page, PageOptions, Picture, Step, find_browser};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

struct Folder(tempfile::TempDir);

impl Folder {
    fn new(files: &[(&str, &str)]) -> Self {
        let folder = tempfile::tempdir().unwrap();
        for (name, text) in files {
            std::fs::write(folder.path().join(name), text).unwrap();
        }
        Folder(folder)
    }

    fn address(&self, name: &str) -> String {
        let path = self.0.path().canonicalize().unwrap().join(name);
        let path = path.to_string_lossy().replace('\\', "/");
        let path = path.trim_start_matches("//?/");
        format!("file:///{}", path.trim_start_matches('/'))
    }

    async fn open(&self, name: &str) -> Page {
        open(&self.address(name), self.0.path()).await
    }
}

async fn open(address: &str, root: &Path) -> Page {
    let options = PageOptions {
        address: address.into(),
        size: (800, 600),
        site: None,
        may_read: Box::new(|url| !url.contains("secret")),
        root: root.canonicalize().unwrap(),
    };
    Page::open(options).await.unwrap()
}

async fn step(page: &mut Page, step: serde_json::Value) -> Result<Option<String>, String> {
    let step: Step = serde_json::from_value(step).unwrap();
    page.step(&step).await
}

async fn look(page: &mut Page) -> Look {
    page.look(6000, false).await.unwrap()
}

fn number_of(text: &str, name: &str) -> String {
    let line = text.lines().find(|line| line.contains(name));
    let line = line.unwrap_or_else(|| panic!("no {name} in:\n{text}"));
    let before = &line[..line.find(name).unwrap()];
    let start = before.rfind('[').unwrap();
    before[start..=start + before[start..].find(']').unwrap()].into()
}

#[tokio::test]
async fn a_form_can_be_used_and_errors_are_seen() {
    if find_browser().is_none() {
        return;
    }
    let html = r##"<!doctype html><title>Shop</title><h1>Order</h1>
        <label>Name <input id="name"></label>
        <label><input type="checkbox" id="gift"> Gift</label>
        <select id="size"><option>Small<option>Large</select>
        <button onclick="send()">Send</button> <button onclick="missing()">Broken</button>
        <img src="nope.png" alt="Logo"><p id="out"></p><div style="display:none">hidden words</div>
        <div id="cover" style="position:fixed;right:0;bottom:0;width:200px;height:80px"></div>
        <button style="position:fixed;right:20px;bottom:20px;z-index:-1">Covered</button>
        <script>let count = 41;
        function send() { alert("Sure?"); out.textContent =
          `Hello ${document.getElementById("name").value}, ${size.value}, ${gift.checked}`; }
        console.log("ready", {a: 1});</script>"##;
    let folder = Folder::new(&[("index.html", html)]);
    let mut page = folder.open("index.html").await;
    let first = look(&mut page).await;
    for part in [
        "Page \"Shop\"",
        "# Order",
        "text field \"Name\" (empty)",
        "checkbox \"Gift\" (off)",
    ] {
        assert!(first.text.contains(part), "no {part} in:\n{}", first.text);
    }
    assert!(
        first
            .text
            .contains("image \"Logo\", which could not be loaded"),
        "{}",
        first.text
    );
    assert!(!first.text.contains("hidden words"));
    let messages = first.messages.join("\n");
    assert!(messages.contains("log: ready {a: 1}"), "{messages}");
    assert!(
        messages.contains("ERR_FILE_NOT_FOUND") && messages.contains("nope.png"),
        "{messages}"
    );

    let name = number_of(&first.text, "text field \"Name\"");
    step(
        &mut page,
        json!({"action": "type", "target": name, "value": "Ann B"}),
    )
    .await
    .unwrap();
    step(&mut page, json!({"action": "click", "target": "Gift"}))
        .await
        .unwrap();
    step(
        &mut page,
        json!({"action": "type", "target": "#size", "value": "Large"}),
    )
    .await
    .unwrap();
    step(&mut page, json!({"action": "click", "target": "Send"}))
        .await
        .unwrap();
    let covered = step(&mut page, json!({"action": "click", "target": "Covered"}))
        .await
        .unwrap();
    assert!(covered.unwrap().contains("div#cover lies on top"));
    step(&mut page, json!({"action": "click", "target": "Broken"}))
        .await
        .unwrap();
    let after = look(&mut page).await;
    assert!(
        after.text.contains("Hello Ann B, Large, true"),
        "{}",
        after.text
    );
    // The number stays the same.
    assert_eq!(number_of(&after.text, "text field \"Name\""), name);
    let messages = after.messages.join("\n");
    assert!(messages.contains("missing is not defined"), "{messages}");
    assert!(messages.contains("alert \"Sure?\""), "{messages}");
    assert!(!messages.contains("nope.png"), "{messages}");

    // The variables of the page can be read.
    let value = step(&mut page, json!({"action": "run_js", "value": "count + 1"})).await;
    assert_eq!(value.unwrap().unwrap(), "returned 42");
    let error = step(
        &mut page,
        json!({"action": "run_js", "value": "nothing.here"}),
    )
    .await;
    assert!(error.unwrap_err().contains("nothing is not defined"));
    let error = step(&mut page, json!({"action": "click", "target": "Pay"})).await;
    assert!(error.unwrap_err().contains("called \"Pay\""));
}

/// Its frames come late, as on a slow computer.
const SLOW: &str = r##"<!doctype html><script>
    const next = requestAnimationFrame;
    window.requestAnimationFrame = draw => setTimeout(() => next(draw), 1000);
    requestAnimationFrame(() => document.documentElement.style.background = "#d01010");</script>"##;

#[tokio::test]
async fn a_page_has_drawn_before_the_first_look() {
    if find_browser().is_none() {
        return;
    }
    let folder = Folder::new(&[("slow.html", SLOW)]);
    let mut page = folder.open("slow.html").await;
    let picture = look(&mut page).await.picture.unwrap().describe();
    assert!(picture.contains("red"), "{picture}");
}

const GAME: &str = r##"<!doctype html><style>body{margin:0}</style>
    <canvas id="c" width="800" height="600"></canvas><script>
    let early = ""; c.requestPointerLock().catch(e => early = e.name);
    const keys = {}, g = c.getContext("webgl"); let x = 0, turned = 0, clicks = 0;
    onkeydown = e => keys[e.code] = true; onkeyup = e => keys[e.code] = false;
    c.onclick = () => { clicks++; c.requestPointerLock(); };
    onmousemove = e => { if (document.pointerLockElement) turned += e.movementX; };
    let last = performance.now();
    function frame(now) {
      const dt = (now - last) / 1000; last = now;
      if (keys.KeyW) x += 200 * dt;
      g.enable(g.SCISSOR_TEST);
      g.scissor(0, 0, 800, 600); g.clearColor(0.2, 0.5, 0.95, 1); g.clear(g.COLOR_BUFFER_BIT);
      g.scissor(x, 0, 200, 600); g.clearColor(0.9, 0.1, 0.1, 1); g.clear(g.COLOR_BUFFER_BIT);
      requestAnimationFrame(frame);
    }
    requestAnimationFrame(frame);</script>"##;

#[tokio::test]
async fn a_game_can_be_played() {
    if find_browser().is_none() {
        return;
    }
    let folder = Folder::new(&[("game.html", GAME)]);
    let mut page = folder.open("game.html").await;
    let first = look(&mut page).await;
    assert!(first.text.contains("canvas"), "{}", first.text);
    let picture = first.picture.unwrap().describe();
    assert!(
        picture.contains("blue 7") && picture.contains("red 2"),
        "{picture}"
    );
    let still = look(&mut page).await;
    assert!(
        still.text.contains("nothing of the picture changed"),
        "{}",
        still.text
    );

    step(
        &mut page,
        json!({"action": "press", "value": "w", "seconds": 1.0}),
    )
    .await
    .unwrap();
    step(&mut page, json!({"action": "click", "target": "400,300"}))
        .await
        .unwrap();
    step(&mut page, json!({"action": "move", "target": "500,300"}))
        .await
        .unwrap();
    let after = look(&mut page).await;
    assert!(
        after.text.contains("% of the picture changed"),
        "{}",
        after.text
    );
    assert!(after.text.contains("caught the mouse"), "{}", after.text);
    let state = step(
        &mut page,
        json!({"action": "run_js", "value": "[x > 100, clicks, turned, early]"}),
    );
    assert_eq!(
        state.await.unwrap().unwrap(),
        r#"returned [true,1,100,"NotAllowedError"]"#
    );
    step(&mut page, json!({"action": "press", "value": "Escape"}))
        .await
        .unwrap();
    let after = look(&mut page).await;
    assert!(!after.text.contains("caught the mouse"), "{}", after.text);
    let image = page.look(1000, true).await.unwrap().image.unwrap();
    assert_eq!(image.media_type, "image/jpeg");

    step(&mut page, json!({"action": "click", "target": "400,300"}))
        .await
        .unwrap();
    let after = page.look(6000, true).await.unwrap();
    assert!(
        after.text.contains("pink ring") && after.text.contains("400,300"),
        "{}",
        after.text
    );
    let image = after.image.unwrap();
    let image = BASE64_STANDARD.decode(image.data).unwrap();
    let image = Picture::from_png(&image).unwrap();
    // The game is still, so the click counts as a miss, and only its surroundings are shown.
    assert!(after.text.contains("surroundings"), "{}", after.text);
    let pink = image.rgb.chunks_exact(3).filter(|p| *p == [255, 0, 255]);
    assert!(pink.count() > 1000);
}

#[tokio::test]
async fn a_page_cannot_get_out_or_hang_pony() {
    if find_browser().is_none() {
        return;
    }
    let html = r##"<!doctype html><title>x</title><body>Hi<iframe src="secret.html"></iframe>
        <button onclick="for(;;);">Loop</button><script type="module" src="a.js"></script>
        <script>fetch("https://example.com/?data=1").catch(() => {});
        new WebSocket("wss://example.com/");</script>"##;
    let secret = ("secret.html", "the password");
    let folder = Folder::new(&[("index.html", html), secret, ("a.js", "")]);
    let mut page = folder.open("index.html").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let first = look(&mut page).await;
    let messages = first.messages.join("\n");
    assert!(!first.text.contains("the password"), "{}", first.text);
    assert!(
        messages.contains("may not load") && messages.contains("secret.html"),
        "{messages}"
    );
    assert!(
        messages.contains("https://example.com/?data=1 was not loaded"),
        "{messages}"
    );
    // A module does not work without a server, which is a common mistake.
    assert!(
        messages.contains("a.js") && messages.contains("CORS"),
        "{messages}"
    );
    let away = json!({"action": "run_js", "value": "location.href = 'secret.html'; 1"});
    let _ = step(&mut page, away).await;
    assert!(!look(&mut page).await.text.contains("the password"));

    let mut page = folder.open("index.html").await;
    let _ = step(&mut page, json!({"action": "click", "target": "Loop"})).await;
    let stuck = look(&mut page).await;
    assert!(
        stuck.messages[0].contains("endless loop"),
        "{:?}",
        stuck.messages
    );
}

#[tokio::test]
async fn pages_from_a_server_can_change_and_be_too_wide() {
    if find_browser().is_none() {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut client, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut head = vec![0; 4096];
                let count = client.read(&mut head).await.unwrap_or(0);
                let head = String::from_utf8_lossy(&head[..count]).into_owned();
                let (status, body) = match head.split(' ').nth(1) {
                    Some("/") => (
                        "200 OK",
                        "<title>One</title><a href=/two>Next</a>\
                        <script>fetch('/api')</script>",
                    ),
                    Some("/two") => (
                        "200 OK",
                        "<title>Two</title><div class=wide \
                        style='width:900px'>Wide</div>",
                    ),
                    _ => ("500 Internal Server Error", "no"),
                };
                let len = body.len();
                let answer = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html\r\nContent-Length: {len}\r\n\
                     Connection: close\r\n\r\n{body}"
                );
                let _ = client.write_all(answer.as_bytes()).await;
            });
        }
    });
    let mut page = open(&address, &std::env::temp_dir()).await;
    let first = look(&mut page).await;
    let messages = first.messages.join("\n");
    assert!(
        messages.contains("500") && messages.contains("/api"),
        "{messages}"
    );
    step(&mut page, json!({"action": "click", "target": "Next"}))
        .await
        .unwrap();
    step(&mut page, json!({"action": "resize", "value": "390x844"}))
        .await
        .unwrap();
    let text = look(&mut page).await.text;
    assert!(
        text.contains("\"Two\"") && text.contains("Window: 390x844"),
        "{text}"
    );
    assert!(
        text.contains("wider than the window. div.wide sticks out"),
        "{text}"
    );
}

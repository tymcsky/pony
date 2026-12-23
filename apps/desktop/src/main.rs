//! Pony's desktop app: a window around the interface in `apps/ui`.
//!
//! The work happens elsewhere. Sessions live in Pony's background process, and `pony-app` answers
//! what the interface asks about them and about the project's files and terminals.

// Windows opens a console next to the window otherwise.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::path::{Path, PathBuf};

use pony_app::App;
use serde_json::{Value, json};
use tauri::{
    AppHandle, Emitter, Manager, State, Url, UserAttentionType, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder, async_runtime,
};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

#[tauri::command]
async fn call(
    method: String,
    params: Value,
    window: WebviewWindow,
    app: State<'_, App>,
) -> Result<Value, String> {
    match method.strip_prefix("app/") {
        Some(method) => own(method, &params, &window, &app).await,
        None => app.call(&method, params).await,
    }
}

/// The interface listens now.
#[tauri::command]
async fn ready(app: State<'_, App>) -> Result<(), String> {
    app.connect().await
}

/// What needs the window or the desktop.
async fn own(
    method: &str,
    params: &Value,
    window: &WebviewWindow,
    app: &App,
) -> Result<Value, String> {
    let handle = window.app_handle();
    let text = |name: &str| params[name].as_str().unwrap_or_default();
    match method {
        "pick_folder" => {
            let dialog = handle.dialog().file().set_parent(window);
            let dialog = dialog.set_title("Choose the project folder");
            let picked = async_runtime::spawn_blocking(move || dialog.blocking_pick_folder());
            let picked = picked.await.map_err(|error| error.to_string())?;
            let path = picked.map(|path| path.into_path());
            let path = path.transpose().map_err(|error| error.to_string())?;
            Ok(json!(path))
        }
        "pick_file" => {
            let endings = params["extensions"].as_array().into_iter().flatten();
            let endings: Vec<&str> = endings.filter_map(Value::as_str).collect();
            let dialog = handle.dialog().file().set_parent(window);
            let dialog = dialog.set_title(text("title"));
            let dialog = dialog.add_filter(text("kind"), &endings);
            let picked = async_runtime::spawn_blocking(move || dialog.blocking_pick_file());
            let picked = picked.await.map_err(|error| error.to_string())?;
            let path = picked.map(|path| path.into_path());
            let path = path.transpose().map_err(|error| error.to_string())?;
            Ok(json!(path))
        }
        "open_url" => {
            let url = Url::parse(text("url")).map_err(|error| error.to_string())?;
            // Anything else could start a program.
            if !["http", "https"].contains(&url.scheme()) {
                return Err("Only web pages can be opened.".into());
            }
            let opened = handle.opener().open_url(url, None::<&str>);
            opened.map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        "reveal" => {
            let path = app.file(text("cwd"), text("path"))?;
            let shown = handle.opener().reveal_item_in_dir(path);
            shown.map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        "open_file" => {
            let path = app.file(text("cwd"), text("path"))?;
            if !can_open(&path) {
                return Err("Pony does not open files of this kind. Show it in its folder.".into());
            }
            let path = path.to_string_lossy();
            let opened = handle.opener().open_path(path, None::<&str>);
            opened.map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        "notify" => {
            let _ = window.request_user_attention(Some(UserAttentionType::Informational));
            let notification = handle.notification().builder();
            let shown = notification.title(text("title")).body(text("body")).show();
            shown.map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        "start_at_login" => {
            let start = handle.autolaunch();
            let is_on = start.is_enabled().unwrap_or(false);
            let changed = match params["enabled"].as_bool() {
                Some(true) => start.enable(),
                // Without an entry, there is nothing to remove.
                Some(false) if is_on => start.disable(),
                _ => Ok(()),
            };
            changed.map_err(|error| error.to_string())?;
            Ok(Value::Null)
        }
        _ => Err(format!("The app does not know {method}.")),
    }
}

/// Whether a file only shows something. Others could start a program, and the agent wrote them.
fn can_open(path: &Path) -> bool {
    const KINDS: [&str; 15] = [
        "html", "htm", "svg", "pdf", "png", "jpg", "jpeg", "gif", "webp", "csv", "md", "txt",
        "xlsx", "docx", "pptx",
    ];
    let ending = path.extension().and_then(|ending| ending.to_str());
    ending.is_some_and(|ending| KINDS.contains(&ending.to_lowercase().as_str()))
}

/// The window only ever shows the interface. The preview is a frame inside of it.
fn may_open(url: &Url) -> bool {
    let host = url.host_str().unwrap_or_default();
    let own = url.scheme() == "tauri" || host == "tauri.localhost";
    let dev = cfg!(debug_assertions) && host == "127.0.0.1" && url.port() == Some(5199);
    // Outside of Windows, frames are asked about as well.
    let local = ["localhost", "127.0.0.1"].contains(&host) || host.ends_with(".localhost");
    let frame = cfg!(not(windows)) && (local || url.as_str() == "about:blank");
    own || dev || frame
}

/// The interface has its own menu for a right click. This also covers the preview.
#[cfg(windows)]
fn hide_browser_menu(
    controller: &webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Controller,
) -> windows_core::Result<()> {
    use webview2_com::{
        ContextMenuRequestedEventHandler, Microsoft::Web::WebView2::Win32::ICoreWebView2_11,
    };
    use windows_core::Interface;

    let handler = ContextMenuRequestedEventHandler::create(Box::new(|_, event| match event {
        Some(event) => unsafe { event.SetHandled(true) },
        None => Ok(()),
    }));
    let mut token = 0;
    unsafe {
        let webview: ICoreWebView2_11 = controller.CoreWebView2()?.cast()?;
        webview.add_ContextMenuRequested(&handler, &mut token)
    }
}

fn show(handle: &AppHandle) {
    if let Some(window) = handle.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// The installer puts `pony` next to the app. A developer has it in the path.
fn pony() -> PathBuf {
    let name = format!("pony{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe().ok();
    let beside = beside.map(|own| own.with_file_name(&name));
    beside.filter(|path| path.is_file()).unwrap_or(name.into())
}

/// Given when the user signs in to the computer. There is no window then.
const BACKGROUND: &str = "--background";

fn main() {
    if std::env::args().any(|arg| arg == BACKGROUND) {
        if let Err(error) = async_runtime::block_on(pony_app::start_background(pony())) {
            eprintln!("{error:#}");
        }
        return;
    }
    tauri::Builder::default()
        // This has to come first: a second start only shows the window of the first one.
        .plugin(tauri_plugin_single_instance::init(|handle, _, _| {
            show(handle);
        }))
        .plugin(tauri_plugin_window_state::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            MacosLauncher::LaunchAgent,
            Some(vec![BACKGROUND]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .setup(|tauri| {
            let handle = tauri.handle().clone();
            tauri.manage(App::new(pony(), move |notification| {
                let _ = handle.emit("notification", notification);
            })?);
            let window = WebviewWindowBuilder::new(tauri, "main", WebviewUrl::default())
                .title("Pony")
                .inner_size(1360.0, 860.0)
                .min_inner_size(380.0, 480.0)
                // Files that are dropped go to the page, as pictures for a message.
                .disable_drag_drop_handler()
                .on_navigation(may_open)
                // Pasting with the mouse would bring up a question otherwise.
                .enable_clipboard_access()
                .build()?;
            #[cfg(windows)]
            window.with_webview(|webview| {
                if let Err(error) = hide_browser_menu(&webview.controller()) {
                    eprintln!("The menu of the browser stays: {error}");
                }
            })?;
            #[cfg(not(windows))]
            let _ = window;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![call, ready])
        .run(tauri::generate_context!())
        .expect("the window cannot be opened");
}

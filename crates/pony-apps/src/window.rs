//! A program with a window, on Windows.
//!
//! It is read and used through UI Automation, which screen readers use too, and through messages to
//! the window. Neither moves the user's mouse nor needs the window in front, so they can go on
//! working. The price is that a program which reads the keyboard or the mouse directly, as some
//! games do, does not notice the steps.

// Windows names its constants like this, and they are also used as patterns.
#![allow(non_upper_case_globals)]

use std::{
    process::Stdio,
    sync::{Arc, Mutex, mpsc},
    time::{Duration, Instant},
};

use async_trait::async_trait;
use base64::{Engine, prelude::BASE64_STANDARD};
use pony_protocol::model::ImageData;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::oneshot,
    time::{sleep, timeout},
};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, POINT, RECT, WPARAM},
        Graphics::Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, ScreenToClient, SelectObject,
        },
        Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
        },
        UI::{
            Accessibility::*,
            HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext},
            Input::KeyboardAndMouse::{MAPVK_VK_TO_VSC, MapVirtualKeyW},
            WindowsAndMessaging::*,
        },
    },
    core::{BOOL, BSTR, Interface},
};

use crate::{
    App, Do, Group, Look, Picture, Step,
    clicks::Clicks,
    keys::{Chord, Key},
    parse_point, parse_ref, parse_size, start,
};

/// A first start may have to build the program.
const START_TIME: Duration = Duration::from_secs(180);
const ANSWER_TIME: Duration = Duration::from_secs(45);
/// How long the program can take for one question, in milliseconds.
const PATIENCE: u32 = 4_000;
const MAX_ELEMENTS: usize = 600;
const MAX_DEPTH: usize = 60;
const MAX_PRINTED: usize = 3_000;
const SMALL_PICTURE: usize = 240;
/// Also shows what the graphics card has drawn.
const WITH_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);

pub struct Window {
    child: Child,
    group: Arc<Group>,
    printed: Arc<Mutex<Vec<u8>>>,
    /// The thread that talks to the window. It ends when this is dropped.
    work: mpsc::Sender<Job>,
    before: Option<Picture>,
    clicks: Clicks,
}

type Job = Box<dyn FnOnce(&mut Hand) + Send>;

/// What the look at a window found.
struct Seen {
    text: String,
    picture: Option<Picture>,
    /// Whether the window tells nothing about its content.
    is_silent: bool,
}

impl Window {
    /// Starts a command and waits until it shows a window.
    pub async fn open(mut command: Command) -> Result<Self, String> {
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let cannot = |error: std::io::Error| format!("Cannot start it: {error}");
        command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .kill_on_drop(true);
        let mut child = command.spawn().map_err(cannot)?;
        let group = Arc::new(Group::new(&child).map_err(cannot)?);
        let printed = Arc::default();
        tokio::spawn(collect(child.stdout.take(), Arc::clone(&printed)));
        tokio::spawn(collect(child.stderr.take(), Arc::clone(&printed)));
        let (work, jobs) = mpsc::channel::<Job>();
        std::thread::spawn(move || {
            if let Ok(mut hand) = Hand::new() {
                for job in jobs {
                    job(&mut hand);
                }
            }
        });
        let mut window = Window {
            child,
            group,
            printed,
            work,
            before: None,
            clicks: Clicks::default(),
        };
        let started = Instant::now();
        loop {
            let processes = window.group.processes();
            if !windows_of(&processes).is_empty() {
                break;
            }
            if processes.is_empty() && !matches!(window.child.try_wait(), Ok(None)) {
                // The last output may still be on its way.
                sleep(Duration::from_millis(200)).await;
                let printed = window.take_printed().unwrap_or_default();
                return Err(format!(
                    "The program ended without showing a window. It printed:\n{printed}"
                ));
            }
            if started.elapsed() > START_TIME {
                let printed = window.take_printed().unwrap_or_default();
                return Err(format!(
                    "No window came up. The program printed:\n{printed}"
                ));
            }
            sleep(Duration::from_millis(100)).await;
        }
        // Windows are often still empty at first.
        sleep(Duration::from_millis(800)).await;
        Ok(window)
    }

    fn take_printed(&self) -> Option<String> {
        let bytes = std::mem::take(&mut *self.printed.lock().unwrap());
        let text = String::from_utf8_lossy(&bytes);
        let text = text.trim();
        // The end says why something failed.
        let mut from = text.len().saturating_sub(MAX_PRINTED);
        while !text.is_char_boundary(from) {
            from += 1;
        }
        (!text.is_empty()).then(|| text[from..].to_owned())
    }

    async fn ask<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Hand, &[u32]) -> Result<T, String> + Send + 'static,
    ) -> Result<T, String> {
        let (sender, answer) = oneshot::channel();
        let processes = self.group.processes();
        let gone = || "The window can no longer be reached.".to_owned();
        self.work
            .send(Box::new(move |hand| {
                let _ = sender.send(job(hand, &processes));
            }))
            .map_err(|_| gone())?;
        match timeout(ANSWER_TIME, answer).await {
            Ok(answer) => answer.map_err(|_| gone())?,
            Err(_) => Err("The program does not answer. It may hang.".into()),
        }
    }
}

async fn collect(pipe: Option<impl AsyncRead + Unpin>, printed: Arc<Mutex<Vec<u8>>>) {
    const MAX_KEPT: usize = 256 * 1024;
    let Some(mut pipe) = pipe else { return };
    let mut buffer = vec![0; 8 * 1024];
    while let Ok(count @ 1..) = pipe.read(&mut buffer).await {
        let mut printed = printed.lock().unwrap();
        printed.extend_from_slice(&buffer[..count]);
        let extra = printed.len().saturating_sub(MAX_KEPT);
        printed.drain(..extra);
    }
}

#[async_trait]
impl App for Window {
    async fn step(&mut self, step: &Step) -> Result<Option<String>, String> {
        let hold = match step.action {
            Do::Wait => {
                sleep(step.seconds(1.0)).await;
                return Ok(None);
            }
            Do::RunJs | Do::Reload => {
                return Err(
                    "This only works for pages. To start a program again, open it again.".into(),
                );
            }
            _ => step.seconds(0.05),
        };
        let own = step.clone();
        let note = self.ask(move |hand, processes| hand.step(&own, hold, processes));
        let note = note.await?;
        self.clicks.add(step);
        sleep(Duration::from_millis(150)).await;
        Ok(note)
    }

    async fn look(&mut self, max: usize, with_image: bool) -> Result<Look, String> {
        sleep(Duration::from_millis(200)).await;
        let mut look = Look::default();
        if windows_of(&self.group.processes()).is_empty() {
            let status = self.child.try_wait().ok().flatten();
            look.text = match (self.group.processes().is_empty(), status) {
                (true, Some(status)) => format!("The program has ended ({status})."),
                _ => "The program still runs, but has no window.".into(),
            };
        } else {
            let seen = self
                .ask(move |hand, processes| hand.look(processes, max))
                .await?;
            look.text = seen.text;
            look.draws = seen.is_silent;
            if let Some(mut picture) = seen.picture {
                let small = picture.shrink(SMALL_PICTURE);
                let changed = self.before.as_ref().and_then(|b| small.changed(b));
                if let Some(changed) = changed {
                    let changed = crate::web::percent(changed);
                    look.text.push_str(&format!(
                        "\nSince the last look, {changed} of the picture changed."
                    ));
                }
                self.before = Some(small.clone());
                look.picture = Some(small);
                let shown = with_image.then_some(&mut picture);
                if let Some(clicks) = self.clicks.show(shown, changed) {
                    look.text.push('\n');
                    look.text.push_str(&clicks);
                }
                if with_image {
                    look.image = Some(ImageData {
                        media_type: "image/png".into(),
                        data: BASE64_STANDARD.encode(picture.to_png()?),
                    });
                }
            }
        }
        if let Some(printed) = self.take_printed() {
            look.messages.push(format!("printed: {printed}"));
        }
        Ok(look)
    }
}

/// The windows of these processes that can be seen, the one in front first.
fn windows_of(processes: &[u32]) -> Vec<isize> {
    struct Search<'a> {
        processes: &'a [u32],
        found: Vec<isize>,
    }
    unsafe extern "system" fn add(window: HWND, search: LPARAM) -> BOOL {
        // SAFETY: `search` is the structure that the call below passes on, and nobody else uses it.
        // The other calls take any window.
        unsafe {
            let search = &mut *(search.0 as *mut Search<'_>);
            let mut process = 0;
            GetWindowThreadProcessId(window, Some(&mut process));
            let mut area = RECT::default();
            let _ = GetWindowRect(window, &mut area);
            let large = area.right - area.left > 1 && area.bottom - area.top > 1;
            let shown = IsWindowVisible(window).as_bool() && (large || IsIconic(window).as_bool());
            let is_console = class_of(window) == "ConsoleWindowClass";
            if shown && !is_console && search.processes.contains(&process) {
                search.found.push(window.0 as isize);
            }
        }
        true.into()
    }
    let mut search = Search {
        processes,
        found: Vec::new(),
    };
    // SAFETY: `search` lives until the call returns.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut search as isize)) };
    search.found
}

fn class_of(window: HWND) -> String {
    let mut name = [0; 256];
    // SAFETY: the function writes no more than fits.
    let len = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)])
}

fn title_of(window: HWND) -> String {
    let mut name = [0; 256];
    // SAFETY: the function writes no more than fits.
    let len = unsafe { GetWindowTextW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)])
}

fn area_of(window: HWND) -> RECT {
    let mut area = RECT::default();
    // SAFETY: `area` can be written to.
    let _ = unsafe { GetWindowRect(window, &mut area) };
    area
}

/// Something in the window, from the last look.
struct Part {
    element: IUIAutomationElement,
    name: String,
    /// In front of the name.
    kind: &'static str,
    area: RECT,
    /// Whether a person can do something with it.
    usable: bool,
}

/// Reads and uses windows, on a thread of its own.
struct Hand {
    automation: IUIAutomation,
    parts: Vec<Part>,
    /// What is pressed or typed goes to where the last click went, if nothing has the focus.
    last: Option<isize>,
}

type Found<T> = windows::core::Result<T>;

impl Hand {
    fn new() -> Found<Self> {
        // SAFETY: this thread belongs to this structure, and nothing else has set it up.
        unsafe {
            CoInitializeEx(None, COINIT_MULTITHREADED).ok()?;
            // Otherwise Windows would give other numbers for sizes on a large screen.
            SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let automation: IUIAutomation =
                match CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER) {
                    Ok(automation) => automation,
                    Err(_) => CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)?,
                };
            if let Ok(automation) = automation.cast::<IUIAutomation2>() {
                let _ = automation.SetConnectionTimeout(PATIENCE);
                let _ = automation.SetTransactionTimeout(PATIENCE);
                // Setting a value must not bring the window to the front.
                let _ = automation.SetAutoSetFocus(false);
            }
            Ok(Hand {
                automation,
                parts: Vec::new(),
                last: None,
            })
        }
    }

    fn front(processes: &[u32]) -> Result<HWND, String> {
        let windows = windows_of(processes);
        let first = windows
            .first()
            .ok_or("The program has no window any more.")?;
        let window = HWND(*first as *mut _);
        // SAFETY: these take any window.
        unsafe {
            if IsIconic(window).as_bool() {
                let _ = ShowWindow(window, SW_SHOWNOACTIVATE);
                std::thread::sleep(Duration::from_millis(300));
            }
        }
        Ok(window)
    }

    fn look(&mut self, processes: &[u32], max: usize) -> Result<Seen, String> {
        let window = Self::front(processes)?;
        let area = area_of(window);
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let mut text = format!("Window {:?}, {width}x{height}", title_of(window));
        // SAFETY: this takes any window.
        if unsafe { IsHungAppWindow(window) }.as_bool() {
            text.push_str("\nThe window does not react. The program may hang.");
            return Ok(Seen {
                text,
                picture: None,
                is_silent: false,
            });
        }
        let others: Vec<_> = windows_of(processes)
            .into_iter()
            .map(|other| title_of(HWND(other as *mut _)))
            .skip(1)
            .filter(|title| !title.is_empty())
            .collect();
        if !others.is_empty() {
            text.push_str(&format!("\nBehind it: {}", others.join(", ")));
        }
        text.push_str("\n\n");
        let mut lines = Vec::new();
        match self.read(window, &mut lines) {
            Ok(()) if lines.is_empty() => text.push_str(
                "(The window tells nothing about its content. Use points such as 200,150.)",
            ),
            Ok(()) => {
                let all = lines.join("\n");
                let shown = start(&all, max);
                text.push_str(shown);
                if shown.len() < all.len() {
                    text.push_str("\n(There is more in the window.)");
                }
            }
            Err(error) => text.push_str(&format!("(The content cannot be read: {error})")),
        }
        Ok(Seen {
            text,
            picture: capture(window),
            is_silent: self.parts.is_empty(),
        })
    }

    /// Reads what is in the window, at once, so that it does not change meanwhile.
    fn read(&mut self, window: HWND, lines: &mut Vec<String>) -> Found<()> {
        self.parts.clear();
        // SAFETY: all of these are plain calls of COM objects that live on this thread.
        unsafe {
            let request = self.automation.CreateCacheRequest()?;
            for property in [
                UIA_NamePropertyId,
                UIA_ControlTypePropertyId,
                UIA_BoundingRectanglePropertyId,
                UIA_IsEnabledPropertyId,
                UIA_IsOffscreenPropertyId,
                UIA_IsPasswordPropertyId,
                UIA_HasKeyboardFocusPropertyId,
                UIA_ValueValuePropertyId,
                UIA_ToggleToggleStatePropertyId,
                UIA_SelectionItemIsSelectedPropertyId,
            ] {
                request.AddProperty(property)?;
            }
            request.SetTreeScope(TreeScope_Subtree)?;
            request.SetTreeFilter(&self.automation.ControlViewCondition()?)?;
            let root = self
                .automation
                .ElementFromHandleBuildCache(window, &request)?;
            let origin = area_of(window);
            self.add_children(&root, &origin, lines, 0);
        }
        Ok(())
    }

    fn add_children(
        &mut self,
        element: &IUIAutomationElement,
        origin: &RECT,
        lines: &mut Vec<String>,
        depth: usize,
    ) {
        // SAFETY: the element has its children in its cache.
        let children = unsafe { element.GetCachedChildren() };
        let Ok(children) = children else { return };
        // SAFETY: as above, and the index is below the length.
        let count = unsafe { children.Length() }.unwrap_or(0);
        for index in 0..count {
            if lines.len() >= MAX_ELEMENTS || depth > MAX_DEPTH {
                return;
            }
            // SAFETY: as above.
            if let Ok(child) = unsafe { children.GetElement(index) } {
                self.add(&child, origin, lines);
                self.add_children(&child, origin, lines, depth + 1);
            }
        }
    }

    fn add(&mut self, element: &IUIAutomationElement, origin: &RECT, lines: &mut Vec<String>) {
        let property = |id| {
            // SAFETY: the property is in the cache.
            unsafe { element.GetCachedPropertyValue(id) }.unwrap_or_default()
        };
        let is = |id| bool::try_from(&property(id)).unwrap_or(false);
        // SAFETY: these are in the cache too.
        let (name, control, area) = unsafe {
            (
                element
                    .CachedName()
                    .unwrap_or_default()
                    .display()
                    .to_string(),
                element.CachedControlType().unwrap_or_default(),
                element.CachedBoundingRectangle().unwrap_or_default(),
            )
        };
        if is(UIA_IsOffscreenPropertyId) || area.right <= area.left {
            return;
        }
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let name = start(&name, 300).to_owned();
        let kind = kind_of(control);
        let mut line = match kind {
            Some(kind) => {
                self.parts.push(Part {
                    element: element.clone(),
                    name: name.clone(),
                    kind,
                    area: RECT {
                        left: area.left - origin.left,
                        top: area.top - origin.top,
                        right: area.right - origin.left,
                        bottom: area.bottom - origin.top,
                    },
                    usable: true,
                });
                format!("[{}] {kind} {name:?}", self.parts.len())
            }
            None if control == UIA_TextControlTypeId || control == UIA_ImageControlTypeId => {
                if name.is_empty() || lines.last().is_some_and(|last| last.contains(&*name)) {
                    return;
                }
                self.parts.push(Part {
                    element: element.clone(),
                    name: name.clone(),
                    kind: "text",
                    area: RECT {
                        left: area.left - origin.left,
                        top: area.top - origin.top,
                        right: area.right - origin.left,
                        bottom: area.bottom - origin.top,
                    },
                    usable: false,
                });
                name
            }
            None => return,
        };
        if kind.is_some() {
            let value = BSTR::try_from(&property(UIA_ValueValuePropertyId)).unwrap_or_default();
            let value = value.display().to_string();
            if is(UIA_IsPasswordPropertyId) {
                line.push_str(" (a password)");
            } else if !value.is_empty() {
                line.push_str(&format!(" = {:?}", start(&value, 300)));
            }
            match i32::try_from(&property(UIA_ToggleToggleStatePropertyId)) {
                Ok(1) => line.push_str(" (on)"),
                Ok(0) if control == UIA_CheckBoxControlTypeId => line.push_str(" (off)"),
                _ => {}
            }
            if is(UIA_SelectionItemIsSelectedPropertyId) {
                line.push_str(" (selected)");
            }
            if !is(UIA_IsEnabledPropertyId) {
                line.push_str(" (disabled)");
            }
            if is(UIA_HasKeyboardFocusPropertyId) {
                line.push_str(" (has the focus)");
            }
        }
        lines.push(line);
    }

    /// Finds a part by its number or its name. The answer is its place in the list.
    fn find(&mut self, target: &str, window: HWND) -> Result<usize, String> {
        if let Some(number) = parse_ref(target) {
            let index = (number as usize).checked_sub(1);
            let index = index.filter(|index| *index < self.parts.len());
            return index.ok_or_else(|| format!("There is no [{number}] in the window."));
        }
        // Something new may have come up since the last look. The numbers would then be others, but
        // names do not depend on them.
        let read = self.read(window, &mut Vec::new());
        read.map_err(|error| format!("The window cannot be read: {error}"))?;
        let wanted = target.to_lowercase();
        let fits = |exact: bool, usable: bool| {
            self.parts.iter().position(|part| {
                let name = part.name.to_lowercase();
                part.usable == usable
                    && if exact {
                        name == wanted
                    } else {
                        name.contains(&wanted)
                    }
            })
        };
        let found = [(true, true), (false, true), (true, false), (false, false)];
        found
            .into_iter()
            .find_map(|(exact, usable)| fits(exact, usable))
            .ok_or_else(|| format!("Nothing in the window is called {target:?}."))
    }

    /// The point that a target stands for, from the corner of the window.
    fn point(&mut self, target: &str, window: HWND) -> Result<(i32, i32), String> {
        if let Some((x, y)) = parse_point(target) {
            return Ok((x as i32, y as i32));
        }
        let index = self.find(target, window)?;
        let area = self.parts[index].area;
        Ok(((area.left + area.right) / 2, (area.top + area.bottom) / 2))
    }

    fn step(
        &mut self,
        step: &Step,
        hold: Duration,
        processes: &[u32],
    ) -> Result<Option<String>, String> {
        let window = Self::front(processes)?;
        match step.action {
            Do::Click => {
                let target = step.target()?;
                if parse_point(target).is_none() {
                    let index = self.find(target, window)?;
                    let part = &self.parts[index];
                    let note = format!("{} {:?}", part.kind, part.name);
                    // SAFETY: this is a plain call of a COM object that lives on this thread.
                    if !unsafe { part.element.CurrentIsEnabled() }.is_ok_and(BOOL::as_bool) {
                        return Err(format!("{note} is disabled or gone."));
                    }
                    if use_part(&part.element) {
                        return Ok(Some(note));
                    }
                    let area = part.area;
                    let at = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
                    self.click(window, at, Button::LEFT, 1, hold);
                    return Ok(Some(note));
                }
                let at = self.point(target, window)?;
                self.click(window, at, Button::LEFT, 1, hold);
            }
            Do::DoubleClick => {
                let at = self.point(step.target()?, window)?;
                self.click(window, at, Button::LEFT, 2, hold);
            }
            Do::RightClick => {
                let at = self.point(step.target()?, window)?;
                self.click(window, at, Button::RIGHT, 1, hold);
            }
            Do::Move => {
                let at = self.point(step.target()?, window)?;
                let (child, place) = child_at(window, at);
                post(child, WM_MOUSEMOVE, 0, place);
            }
            Do::Drag => {
                let from = self.point(step.target()?, window)?;
                let to = self.point(step.value()?, window)?;
                let (child, place) = child_at(window, from);
                post(child, WM_MOUSEMOVE, 0, place);
                post(child, WM_LBUTTONDOWN, 1, place);
                for part in 1..=8 {
                    let between = |from: i32, to: i32| from + (to - from) * part / 8;
                    let at = (between(from.0, to.0), between(from.1, to.1));
                    post(child, WM_MOUSEMOVE, 1, place_in(child, window, at));
                    std::thread::sleep(Duration::from_millis(15));
                }
                post(child, WM_LBUTTONUP, 0, place_in(child, window, to));
            }
            Do::Scroll => {
                let area = area_of(window);
                let middle = ((area.right - area.left) / 2, (area.bottom - area.top) / 2);
                let at = match &step.target {
                    Some(target) => self.point(target, window)?,
                    None => middle,
                };
                let distance = match step.value.as_deref().unwrap_or("down").trim() {
                    "down" => 600.0,
                    "up" => -600.0,
                    other => other
                        .parse::<f64>()
                        .map_err(|_| "Scroll by up, down or a number of pixels.")?,
                };
                let (child, _) = child_at(window, at);
                // Windows counts 120 for one notch of the wheel, and up is positive.
                let notches = (-distance / 100.0).round().clamp(-100.0, 100.0) as i32;
                let place = pack(area.left + at.0, area.top + at.1);
                for _ in 0..notches.abs() {
                    let turn = (120 * notches.signum()) << 16;
                    post(child, WM_MOUSEWHEEL, turn as isize as usize, place);
                }
            }
            Do::Type => return self.type_text(step, window),
            Do::Press => {
                let chord = Chord::parse(step.value()?)?;
                self.press(window, &chord, hold)?;
            }
            Do::Resize => {
                let (width, height) = parse_size(step.value()?)?;
                let flags = SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE;
                // SAFETY: this takes any window.
                let done =
                    unsafe { SetWindowPos(window, None, 0, 0, width as i32, height as i32, flags) };
                done.map_err(|error| error.to_string())?;
            }
            Do::Wait | Do::RunJs | Do::Reload | Do::Close => {}
        }
        Ok(None)
    }

    fn type_text(&mut self, step: &Step, window: HWND) -> Result<Option<String>, String> {
        let text = step.value.as_deref().unwrap_or_default();
        let mut note = None;
        if let Some(target) = &step.target {
            if parse_point(target).is_some() {
                let at = self.point(target, window)?;
                self.click(window, at, Button::LEFT, 1, Duration::ZERO);
            } else {
                let index = self.find(target, window)?;
                let part = &self.parts[index];
                note = Some(format!("{} {:?}", part.kind, part.name));
                // SAFETY: these are plain calls of COM objects that live on this thread.
                let set = unsafe {
                    let id = UIA_ValuePatternId;
                    let field = part
                        .element
                        .GetCurrentPatternAs::<IUIAutomationValuePattern>(id);
                    field.and_then(|field| field.SetValue(&BSTR::from(text)))
                };
                if set.is_ok() {
                    return Ok(note);
                }
                let area = part.area;
                let at = ((area.left + area.right) / 2, (area.top + area.bottom) / 2);
                self.click(window, at, Button::LEFT, 1, Duration::ZERO);
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        let focus = self.focus(window);
        for unit in text
            .replace("\r\n", "\r")
            .replace('\n', "\r")
            .encode_utf16()
        {
            post(focus, WM_CHAR, usize::from(unit), 1);
        }
        Ok(note)
    }

    /// The part of the window that gets the keys.
    fn focus(&self, window: HWND) -> HWND {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        // SAFETY: `info` has its size set and can be written to.
        let known = unsafe {
            let thread = GetWindowThreadProcessId(window, None);
            GetGUIThreadInfo(thread, &mut info).is_ok()
        };
        if known && !info.hwndFocus.is_invalid() {
            return info.hwndFocus;
        }
        // A program that is not in front has no focus. The place of the last click comes closest.
        match self.last.map(|last| HWND(last as *mut _)) {
            // SAFETY: these take any window.
            Some(last) if last == window || unsafe { IsChild(window, last) }.as_bool() => last,
            _ => window,
        }
    }

    fn press(&self, window: HWND, chord: &Chord, hold: Duration) -> Result<(), String> {
        let modified = chord.ctrl || chord.alt || chord.meta;
        if modified && chord.keys.len() > 1 {
            return Err(
                "Keys together with Ctrl, Alt or Win do not reach a window in the \
                        background. Use its menus and buttons instead."
                    .into(),
            );
        }
        let focus = self.focus(window);
        let codes = chord.keys.iter().map(|key| {
            let number = u32::from(key.number());
            // SAFETY: this only looks up a number.
            let scan = unsafe { MapVirtualKeyW(number, MAPVK_VK_TO_VSC) };
            let extended = matches!(key, Key::Named(_)) && matches!(number, 33..=40 | 45 | 46);
            (number as usize, 1 | scan << 16 | u32::from(extended) << 24)
        });
        let codes: Vec<_> = codes.collect();
        for (number, code) in &codes {
            post(focus, WM_KEYDOWN, *number, *code as isize);
        }
        let until = Instant::now() + hold;
        while Instant::now() < until {
            std::thread::sleep(Duration::from_millis(33).min(hold));
            // A key that stays down comes again and again.
            if let Some((number, code)) = codes.last()
                && Instant::now() < until
                && hold > Duration::from_millis(300)
            {
                post(focus, WM_KEYDOWN, *number, (*code | 1 << 30) as isize);
            }
        }
        for (number, code) in codes.iter().rev() {
            post(focus, WM_KEYUP, *number, (*code | 0b11 << 30) as isize);
        }
        Ok(())
    }

    fn click(&mut self, window: HWND, at: (i32, i32), button: Button, times: u32, hold: Duration) {
        let (child, place) = child_at(window, at);
        self.last = Some(child.0 as isize);
        post(child, WM_MOUSEMOVE, 0, place);
        for count in 0..times {
            let down = if count == 0 {
                button.down
            } else {
                button.double
            };
            post(child, down, button.held, place);
            std::thread::sleep(hold);
            post(child, button.up, 0, place);
        }
    }
}

struct Button {
    down: u32,
    double: u32,
    up: u32,
    held: usize,
}

impl Button {
    const LEFT: Self = Button {
        down: WM_LBUTTONDOWN,
        double: WM_LBUTTONDBLCLK,
        up: WM_LBUTTONUP,
        held: 1,
    };
    const RIGHT: Self = Button {
        down: WM_RBUTTONDOWN,
        double: WM_RBUTTONDBLCLK,
        up: WM_RBUTTONUP,
        held: 2,
    };
}

/// Does what a click on the element would do. Returns whether that is possible.
fn use_part(element: &IUIAutomationElement) -> bool {
    // A button that opens a dialog only answers once the dialog is closed, so it counts as done if
    // there is no answer in time.
    let done = |result: Found<()>| match result {
        Ok(()) => true,
        Err(error) => error.code().0 as u32 == UIA_E_TIMEOUT,
    };
    // SAFETY: these are plain calls of COM objects that live on this thread.
    unsafe {
        if let Ok(pattern) =
            element.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
        {
            return done(pattern.Invoke());
        }
        if let Ok(pattern) =
            element.GetCurrentPatternAs::<IUIAutomationTogglePattern>(UIA_TogglePatternId)
        {
            return done(pattern.Toggle());
        }
        if let Ok(pattern) = element
            .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
        {
            return done(pattern.Select());
        }
        if let Ok(pattern) = element
            .GetCurrentPatternAs::<IUIAutomationExpandCollapsePattern>(UIA_ExpandCollapsePatternId)
        {
            let open = pattern.CurrentExpandCollapseState();
            return done(match open {
                Ok(ExpandCollapseState_Collapsed) => pattern.Expand(),
                _ => pattern.Collapse(),
            });
        }
    }
    false
}

fn kind_of(control: UIA_CONTROLTYPE_ID) -> Option<&'static str> {
    Some(match control {
        UIA_ButtonControlTypeId | UIA_SplitButtonControlTypeId => "button",
        UIA_CheckBoxControlTypeId => "checkbox",
        UIA_ComboBoxControlTypeId => "list",
        UIA_EditControlTypeId => "text field",
        UIA_DocumentControlTypeId => "document",
        UIA_HyperlinkControlTypeId => "link",
        UIA_ListItemControlTypeId | UIA_DataItemControlTypeId => "entry",
        UIA_MenuItemControlTypeId => "menu item",
        UIA_RadioButtonControlTypeId => "radio",
        UIA_SliderControlTypeId => "slider",
        UIA_SpinnerControlTypeId => "number field",
        UIA_TabItemControlTypeId => "tab",
        UIA_TreeItemControlTypeId => "tree entry",
        UIA_ProgressBarControlTypeId => "progress",
        _ => return None,
    })
}

fn pack(x: i32, y: i32) -> isize {
    ((y & 0xffff) << 16 | x & 0xffff) as isize
}

fn post(window: HWND, message: u32, first: usize, second: isize) {
    // SAFETY: a posted message with these numbers is safe for any window. It may be gone, which
    // only makes this fail.
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(first), LPARAM(second)) };
}

/// A point of the window, as its part `child` counts it.
fn place_in(child: HWND, window: HWND, (x, y): (i32, i32)) -> isize {
    let area = area_of(window);
    let mut point = POINT {
        x: area.left + x,
        y: area.top + y,
    };
    // SAFETY: `point` can be written to.
    let _ = unsafe { ScreenToClient(child, &mut point) };
    pack(point.x, point.y)
}

/// The innermost part of the window at a point.
fn child_at(window: HWND, at: (i32, i32)) -> (HWND, isize) {
    let area = area_of(window);
    let mut child = window;
    for _ in 0..MAX_DEPTH {
        let mut point = POINT {
            x: area.left + at.0,
            y: area.top + at.1,
        };
        // SAFETY: `point` can be written to, and both functions take any window.
        let next = unsafe {
            let _ = ScreenToClient(child, &mut point);
            ChildWindowFromPointEx(child, point, CWP_SKIPINVISIBLE | CWP_SKIPDISABLED)
        };
        if next.is_invalid() || next == child {
            break;
        }
        child = next;
    }
    (child, place_in(child, window, at))
}

/// A picture of the window, also if others are in front of it.
fn capture(window: HWND) -> Option<Picture> {
    let area = area_of(window);
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    if !(1..=8000).contains(&width) || !(1..=8000).contains(&height) {
        return None;
    }
    let info = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width,
            // The first line is at the top.
            biHeight: -height,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    let mut bits = std::ptr::null_mut();
    // SAFETY: the bitmap has four bytes for each pixel, and is read before it is deleted. Everything
    // that is created here is deleted here.
    unsafe {
        let canvas = CreateCompatibleDC(None);
        let bitmap = CreateDIBSection(Some(canvas), &info, DIB_RGB_COLORS, &mut bits, None, 0);
        let mut picture = None;
        if let Ok(bitmap) = bitmap {
            let old = SelectObject(canvas, bitmap.into());
            if PrintWindow(window, canvas, WITH_CONTENT).as_bool() && !bits.is_null() {
                let size = width as usize * height as usize * 4;
                let pixels = std::slice::from_raw_parts(bits.cast::<u8>(), size);
                let rgb = pixels.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]);
                picture = Some(Picture {
                    width: width as usize,
                    height: height as usize,
                    rgb: rgb.collect(),
                });
            }
            SelectObject(canvas, old);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(canvas);
        picture
    }
}

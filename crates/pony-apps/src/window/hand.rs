//! Reads and uses the windows of a program, on a thread of its own.

// Windows names its constants like this, and they are also used as patterns.
#![allow(non_upper_case_globals)]

use std::time::{Duration, Instant};

use windows::{
    Win32::{
        Foundation::{HWND, RECT},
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

use super::{
    capture::{capture, empty_colour},
    messages::{Button, child_at, click_in_dialog, pack, place_in, post},
    owned::{Owned, area_of, class_of, title_of},
    reacts::reacts,
    real::Real,
};
use crate::{
    Do, Picture, Step,
    keys::{Chord, Key},
    parse_point, parse_ref, parse_size, start,
};

/// How long the program can take for one question, in milliseconds.
const PATIENCE: u32 = 4_000;
/// How long a program may take to say what it shows, when it is asked for the first time.
const FIRST_READ: Duration = Duration::from_millis(2_500);
const MAX_ELEMENTS: usize = 600;
const MAX_DEPTH: usize = 60;

/// What the look at a window found.
pub struct Seen {
    pub text: String,
    pub picture: Option<Picture>,
    /// Whether the window tells nothing about its content.
    pub is_silent: bool,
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
    /// Whether it belongs to the title bar.
    in_frame: bool,
}

/// Reads and uses windows, on a thread of its own.
pub struct Hand {
    automation: IUIAutomation,
    parts: Vec<Part>,
    /// The title of the window that they are from.
    title: String,
    /// What is pressed or typed goes to where the last click went, if nothing has the focus.
    last: Option<isize>,
    real: Real,
    /// Whether the window has been read before.
    has_read: bool,
}

type Found<T> = windows::core::Result<T>;

impl Hand {
    pub fn new() -> Found<Self> {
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
                title: String::new(),
                last: None,
                real: Real::default(),
                has_read: false,
            })
        }
    }

    pub fn front(owned: &Owned) -> Result<HWND, String> {
        let windows = owned.windows();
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

    pub fn look(&mut self, owned: &Owned, max: usize) -> Result<Seen, String> {
        let seen = self.look_at_front(owned, max);
        self.real.give_back(owned);
        seen
    }

    fn look_at_front(&mut self, owned: &Owned, max: usize) -> Result<Seen, String> {
        let window = Self::front(owned)?;
        let area = area_of(window);
        let (width, height) = (area.right - area.left, area.bottom - area.top);
        let mut text = format!("Window {:?}, {width}x{height}", title_of(window));
        if !reacts(window) {
            text.push_str("\nThe window does not react. The program may hang.");
            return Ok(Seen {
                text,
                picture: None,
                is_silent: false,
            });
        }
        let others: Vec<_> = owned
            .windows()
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
        let mut read = self.read(window, &mut lines);
        // Browsers, and programs built on them, only begin to say what they show when they are asked.
        if !std::mem::replace(&mut self.has_read, true) {
            let started = Instant::now();
            while (self.is_silent() || self.lacks_page(window)) && started.elapsed() < FIRST_READ {
                std::thread::sleep(Duration::from_millis(400));
                lines.clear();
                read = self.read(window, &mut lines);
            }
        }
        match read {
            Ok(()) if lines.is_empty() => text.push_str(&format!(
                "(The window tells nothing about its content. Use points such as 200,150. They are \
                 counted in the {width}x{height} of this window.)"
            )),
            Ok(()) => {
                let all = lines.join("\n");
                let shown = start(&all, max);
                text.push_str(shown);
                if shown.len() < all.len() {
                    text.push_str("\n(There is more in the window.)");
                }
                if self.is_silent() {
                    text.push_str(&format!(
                        "\n(These are only the parts of its frame. The window does not tell what is \
                         inside. Use points for that, such as 200,150. They are counted in the \
                         {width}x{height} of this window.)"
                    ));
                }
            }
            Err(error) => text.push_str(&format!("(The content cannot be read: {error})")),
        }
        let picture = capture(window);
        if let Some(colour) = picture.as_ref().and_then(|p| empty_colour(p, window)) {
            text.push_str(&format!(
                "\nThe picture shows nothing inside the window but one colour: {colour}. The program \
                 may still be loading, so wait and look again. If that stays so, Pony may not be able \
                 to see what it draws. Steps can still work then, so let the program print what it \
                 does."
            ));
        }
        Ok(Seen {
            text,
            picture,
            is_silent: self.is_silent(),
        })
    }

    /// Whether this is a browser, or a program built on one, that does not show its page yet. Its own
    /// buttons and its address bar are there before that.
    fn lacks_page(&self, window: HWND) -> bool {
        class_of(window).starts_with("Chrome_WidgetWin")
            && self.parts.iter().all(|part| part.kind != "document")
    }

    /// Whether the window tells nothing about what is inside its frame.
    fn is_silent(&self) -> bool {
        self.parts.iter().all(|part| {
            // Some programs draw the frame themselves, with a button without a name and their title.
            let is_title = !part.usable && self.title.contains(&part.name);
            part.in_frame || is_title || part.kind == "button" && part.name.is_empty()
        })
    }

    /// Reads what is in the window, at once, so that it does not change meanwhile.
    fn read(&mut self, window: HWND, lines: &mut Vec<String>) -> Found<()> {
        self.parts.clear();
        self.title = title_of(window);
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
            self.add_children(&root, &origin, lines, 0, false);
        }
        Ok(())
    }

    fn add_children(
        &mut self,
        element: &IUIAutomationElement,
        origin: &RECT,
        lines: &mut Vec<String>,
        depth: usize,
        in_frame: bool,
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
                // SAFETY: this is in the cache.
                let control = unsafe { child.CachedControlType() }.unwrap_or_default();
                let in_frame = in_frame || control == UIA_TitleBarControlTypeId;
                self.add(&child, origin, lines, in_frame);
                self.add_children(&child, origin, lines, depth + 1, in_frame);
            }
        }
    }

    fn add(
        &mut self,
        element: &IUIAutomationElement,
        origin: &RECT,
        lines: &mut Vec<String>,
        in_frame: bool,
    ) {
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
                    in_frame,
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
                    in_frame,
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
    pub fn point(&mut self, target: &str, window: HWND) -> Result<(i32, i32), String> {
        if let Some((x, y)) = parse_point(target) {
            let area = area_of(window);
            let (width, height) = (area.right - area.left, area.bottom - area.top);
            let (x, y) = (x as i32, y as i32);
            return match (0..width).contains(&x) && (0..height).contains(&y) {
                true => Ok((x, y)),
                false => Err(format!(
                    "{x},{y} is outside of the window {:?}, which is in front now and {width}x{height} \
                     large.",
                    title_of(window)
                )),
            };
        }
        let index = self.find(target, window)?;
        let area = self.parts[index].area;
        Ok(((area.left + area.right) / 2, (area.top + area.bottom) / 2))
    }

    pub fn step(
        &mut self,
        step: &Step,
        hold: Duration,
        owned: &Owned,
    ) -> Result<Option<String>, String> {
        let window = Self::front(owned)?;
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
                    // SAFETY: as above.
                    let own = unsafe { part.element.CurrentNativeWindowHandle() };
                    let is_button = part.kind == "button";
                    if is_button && own.is_ok_and(|own| click_in_dialog(window, own)) {
                        return Ok(Some(note));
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
                let (child, _) = child_at(window, at);
                let notches = step.notches()?;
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
            Do::Wait | Do::Zoom | Do::RunJs | Do::Reload | Do::Close => {}
        }
        Ok(None)
    }

    /// Takes a step with the real mouse and keyboard.
    pub fn real_step(
        &mut self,
        step: &Step,
        hold: Duration,
        owned: &Owned,
    ) -> Result<Option<String>, String> {
        if !matches!(
            step.action,
            Do::Click
                | Do::DoubleClick
                | Do::RightClick
                | Do::Move
                | Do::Drag
                | Do::Scroll
                | Do::Type
                | Do::Press
        ) {
            return self.step(step, hold, owned);
        }
        let window = Self::front(owned)?;
        let at = match (&step.target, step.action) {
            (Some(target), _) => Some(self.point(target, window)?),
            (None, Do::Type | Do::Press) => None,
            (None, Do::Scroll) => {
                let area = area_of(window);
                Some(((area.right - area.left) / 2, (area.bottom - area.top) / 2))
            }
            (None, _) => return Err("This action needs a target.".into()),
        };
        let to = match step.action {
            Do::Drag => Some(self.point(step.value()?, window)?),
            _ => None,
        };
        self.real.step(step, window, owned, at, to, hold)?;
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
                        background. Take this step again with real set to true, or use its \
                        menus and buttons."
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
            // Some programs say yes and do nothing.
            return done(pattern.Select())
                && pattern
                    .CurrentIsSelected()
                    .is_ok_and(|selected| selected.as_bool());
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

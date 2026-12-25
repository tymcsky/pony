//! Finds the windows that belong to a program.

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{CloseHandle, FILETIME, HWND, LPARAM, RECT, WPARAM},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        System::{
            Diagnostics::ToolHelp::{
                CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
                TH32CS_SNAPPROCESS,
            },
            SystemInformation::GetSystemTimeAsFileTime,
            Threading::{GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION},
        },
        UI::WindowsAndMessaging::*,
    },
    core::BOOL,
};

/// How long another program may take to show the window.
const HANDOVER: Duration = Duration::from_secs(6);

/// What belongs to a program that Pony started.
#[derive(Clone, Default)]
pub struct Owned {
    pub processes: Vec<u32>,
    /// The window of a program outside the group that this one started or handed its work to.
    pub handed: Option<isize>,
}

impl Owned {
    pub fn has_ended(&self) -> bool {
        self.processes.is_empty() && !self.handed.is_some_and(is_open)
    }

    /// The windows that can be seen, the one in front first.
    pub fn windows(&self) -> Vec<isize> {
        let mut all = visible();
        all.retain(|window| self.has(*window));
        all
    }

    pub fn has(&self, window: isize) -> bool {
        let window = HWND(window as *mut _);
        // SAFETY: this takes any window.
        let owner = unsafe { GetAncestor(window, GA_ROOTOWNER) };
        self.processes.contains(&process_of(window)) || self.handed == Some(owner.0 as isize)
    }
}

/// What was there before a program started, to know which window is new.
pub struct Before {
    windows: Vec<isize>,
    time: u64,
}

impl Before {
    pub fn now() -> Self {
        // SAFETY: this only returns the time.
        let time = unsafe { GetSystemTimeAsFileTime() };
        Before {
            windows: visible(),
            time: number(time),
        }
    }

    /// Some programs, such as those of the Store, only start another one, and Windows shows its window.
    /// Waits for such a window. One that was there before belongs to the person, and so does one of a
    /// program that ran before. If there are several, it is not clear which one it is.
    pub fn wait_for_new(&self) -> Option<isize> {
        let started = Instant::now();
        while started.elapsed() < HANDOVER {
            let mut new = visible();
            new.retain(|window| self.is_new(*window));
            if let [window] = new[..] {
                return Some(window);
            }
            sleep(Duration::from_millis(200));
        }
        None
    }

    /// A new window of a program that one of these processes started, but that Windows did not put into
    /// their group. That is so for some programs of the Store. The shell can wait for such a program
    /// until its window is closed.
    pub fn new_from(&self, processes: &[u32]) -> Option<isize> {
        let mut new = visible();
        new.retain(|window| self.is_new(*window));
        new.into_iter().find(|window| {
            let parent = parent_of(process_of(HWND(*window as *mut _)));
            parent.is_some_and(|parent| processes.contains(&parent))
        })
    }

    fn is_new(&self, window: isize) -> bool {
        if self.windows.contains(&window) {
            return false;
        }
        let window = HWND(window as *mut _);
        // The inside of a Store program is a window of its own for a moment, until Windows puts it into
        // the one that stays.
        if is_cloaked(window) || class_of(window) == "Windows.UI.Core.CoreWindow" {
            return false;
        }
        // Windows puts the window of a Store program into one of its own.
        let mut parts = vec![window];
        // SAFETY: `parts` lives until the call returns, and nobody else uses it meanwhile.
        let _ = unsafe {
            EnumChildWindows(
                Some(window),
                Some(add_part),
                LPARAM(&raw mut parts as isize),
            )
        };
        !title_of(window).is_empty()
            && parts
                .into_iter()
                .any(|part| start_of(process_of(part)).is_some_and(|start| start >= self.time))
    }
}

unsafe extern "system" fn add_part(window: HWND, parts: LPARAM) -> BOOL {
    // SAFETY: `parts` is the list that the call above passes on.
    unsafe { &mut *(parts.0 as *mut Vec<HWND>) }.push(window);
    true.into()
}

/// Whether Windows hides a window that calls itself visible.
fn is_cloaked(window: HWND) -> bool {
    let mut reason = 0_u32;
    let size = size_of::<u32>() as u32;
    // SAFETY: `reason` has the size that is given, and can be written to.
    let known =
        unsafe { DwmGetWindowAttribute(window, DWMWA_CLOAKED, (&raw mut reason).cast(), size) };
    known.is_ok() && reason != 0
}

/// Which process started another one.
fn parent_of(process: u32) -> Option<u32> {
    let mut entry = PROCESSENTRY32W {
        dwSize: size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: `entry` has the size that it names and can be written to, and the handle is closed here.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).ok()?;
        let mut more = Process32FirstW(all, &mut entry);
        while more.is_ok() && entry.th32ProcessID != process {
            more = Process32NextW(all, &mut entry);
        }
        // It was valid, so this cannot fail.
        let _ = CloseHandle(all);
        more.ok()?;
    }
    Some(entry.th32ParentProcessID)
}

/// When a process started.
fn start_of(process: u32) -> Option<u64> {
    let mut times = [FILETIME::default(); 4];
    let [start, end, kernel, user] = &mut times;
    // SAFETY: the handle is closed here, and all four times can be written to.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process).ok()?;
        let known = GetProcessTimes(handle, start, end, kernel, user);
        // It was valid, so this cannot fail.
        let _ = CloseHandle(handle);
        known.ok()?;
    }
    Some(number(times[0]))
}

fn number(time: FILETIME) -> u64 {
    u64::from(time.dwHighDateTime) << 32 | u64::from(time.dwLowDateTime)
}

fn process_of(window: HWND) -> u32 {
    let mut process = 0;
    // SAFETY: this takes any window, and `process` can be written to.
    unsafe { GetWindowThreadProcessId(window, Some(&mut process)) };
    process
}

fn is_open(window: isize) -> bool {
    // SAFETY: this takes any number.
    unsafe { IsWindow(Some(HWND(window as *mut _))) }.as_bool()
}

/// Asks a window to close, as its own button does.
pub fn close(window: isize) {
    // SAFETY: this takes any window. If it is gone, there is nothing to close.
    let _ = unsafe { PostMessageW(Some(HWND(window as *mut _)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
}

/// All windows that can be seen, the one in front first.
fn visible() -> Vec<isize> {
    unsafe extern "system" fn add(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` is the list that the call below passes on, and nobody else uses it.
        // The other calls take any window.
        unsafe {
            let area = area_of(window);
            let large = area.right - area.left > 1 && area.bottom - area.top > 1;
            let shown = IsWindowVisible(window).as_bool() && (large || IsIconic(window).as_bool());
            if shown && class_of(window) != "ConsoleWindowClass" {
                (*(found.0 as *mut Vec<isize>)).push(window.0 as isize);
            }
        }
        true.into()
    }
    let mut found = Vec::new();
    // SAFETY: `found` lives until the call returns.
    let _ = unsafe { EnumWindows(Some(add), LPARAM(&raw mut found as isize)) };
    found
}

pub fn class_of(window: HWND) -> String {
    let mut name = [0; 256];
    // SAFETY: the function writes no more than fits.
    let len = unsafe { GetClassNameW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)])
}

pub fn title_of(window: HWND) -> String {
    let mut name = [0; 256];
    // SAFETY: the function writes no more than fits.
    let len = unsafe { GetWindowTextW(window, &mut name) };
    String::from_utf16_lossy(&name[..usize::try_from(len).unwrap_or(0)])
}

pub fn area_of(window: HWND) -> RECT {
    let mut area = RECT::default();
    // SAFETY: `area` can be written to.
    let _ = unsafe { GetWindowRect(window, &mut area) };
    area
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    use super::*;

    #[test]
    fn the_parent_of_a_process_is_known() {
        // It waits for input.
        let mut child = Command::new("cmd.exe")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let parent = parent_of(child.id());
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(parent, Some(std::process::id()));
        assert_eq!(parent_of(u32::MAX), None);
    }
}

//! Steps in the background: messages to a window, which neither move the mouse nor need the window in
//! front.

use windows::Win32::{
    Foundation::{HWND, LPARAM, POINT, WPARAM},
    Graphics::Gdi::ScreenToClient,
    UI::WindowsAndMessaging::*,
};

use super::owned::{area_of, class_of};

/// Windows can be inside of others, but not without end.
const MAX_DEPTH: usize = 60;

pub struct Button {
    pub down: u32,
    pub double: u32,
    pub up: u32,
    pub held: usize,
}

impl Button {
    pub const LEFT: Self = Button {
        down: WM_LBUTTONDOWN,
        double: WM_LBUTTONDBLCLK,
        up: WM_LBUTTONUP,
        held: 1,
    };
    pub const RIGHT: Self = Button {
        down: WM_RBUTTONDOWN,
        double: WM_RBUTTONDBLCLK,
        up: WM_RBUTTONUP,
        held: 2,
    };
}

/// Clicks a button of a dialog that is not in front. Windows ignores the usual ways there, so this tells
/// the dialog what the button would tell it. Returns whether it is such a button.
pub fn click_in_dialog(window: HWND, button: HWND) -> bool {
    if class_of(window) != "#32770" || class_of(button) != "Button" {
        return false;
    }
    // SAFETY: both take any window.
    let (dialog, number) = unsafe { (GetParent(button), GetDlgCtrlID(button)) };
    match dialog {
        // The upper half stays zero, which stands for a click.
        Ok(dialog) if number != 0 => {
            post(
                dialog,
                WM_COMMAND,
                (number & 0xffff) as usize,
                button.0 as isize,
            );
            true
        }
        _ => false,
    }
}

pub fn pack(x: i32, y: i32) -> isize {
    ((y & 0xffff) << 16 | x & 0xffff) as isize
}

pub fn post(window: HWND, message: u32, first: usize, second: isize) {
    // SAFETY: a posted message with these numbers is safe for any window. It may be gone, which
    // only makes this fail.
    let _ = unsafe { PostMessageW(Some(window), message, WPARAM(first), LPARAM(second)) };
}

/// A point of the window, as its part `child` counts it.
pub fn place_in(child: HWND, window: HWND, (x, y): (i32, i32)) -> isize {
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
pub fn child_at(window: HWND, at: (i32, i32)) -> (HWND, isize) {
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

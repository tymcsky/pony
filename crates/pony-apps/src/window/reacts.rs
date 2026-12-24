//! Finds out whether a window still reacts.

use windows::Win32::{
    Foundation::{HWND, LPARAM, WPARAM},
    UI::WindowsAndMessaging::{IsHungAppWindow, SMTO_NORMAL, SendMessageTimeoutW, WM_NULL},
};

/// How long a window that seems to hang has for an answer, in milliseconds.
const PATIENCE: u32 = 3_000;

/// Windows also counts a program as hanging that has not fetched its input for some seconds, which
/// some games do while they run well. So such a window is asked, too.
pub(super) fn reacts(window: HWND) -> bool {
    // SAFETY: this takes any window.
    !unsafe { IsHungAppWindow(window) }.as_bool() || answers(window)
}

/// Whether the window takes a message that does nothing.
fn answers(window: HWND) -> bool {
    // SAFETY: this takes any window, and the message has no content.
    let answer = unsafe {
        SendMessageTimeoutW(
            window,
            WM_NULL,
            WPARAM(0),
            LPARAM(0),
            // Another option would give up at once on a window that seems to hang.
            SMTO_NORMAL,
            PATIENCE,
            None,
        )
    };
    answer.0 != 0
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, thread, time::Duration};

    use windows::{
        Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, WINDOW_EX_STYLE,
            WINDOW_STYLE,
        },
        core::w,
    };

    use super::*;

    /// Opens a hidden window whose thread lives as long as the returned sender.
    fn open(fetches_messages: bool) -> (HWND, mpsc::Sender<()>) {
        let (send_window, window) = mpsc::channel();
        let (keep, ended) = mpsc::channel::<()>();
        thread::spawn(move || {
            // SAFETY: the window belongs to this thread, which also gets its messages.
            let window = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("test"),
                    WINDOW_STYLE(0),
                    0,
                    0,
                    10,
                    10,
                    None,
                    None,
                    None,
                    None,
                )
            };
            send_window.send(window.unwrap().0 as isize).unwrap();
            let is_open = || ended.try_recv() == Err(mpsc::TryRecvError::Empty);
            while is_open() {
                let mut message = MSG::default();
                // SAFETY: the message is valid for both calls.
                unsafe {
                    while fetches_messages
                        && PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool()
                    {
                        DispatchMessageW(&message);
                    }
                }
                thread::sleep(Duration::from_millis(10));
            }
        });
        (HWND(window.recv().unwrap() as *mut _), keep)
    }

    #[test]
    fn a_window_answers_as_long_as_its_program_works() {
        let (window, _keep) = open(true);
        assert!(answers(window) && reacts(window));
        let (window, _keep) = open(false);
        assert!(!answers(window));
    }
}

//! Shows a small window for a moment, without giving it the focus.

use std::{sync::mpsc, thread, time::Duration};

use windows::{
    Win32::{
        Graphics::Gdi::{CreateSolidBrush, FillRect, GetDC, ReleaseDC},
        System::Com::{COINIT_MULTITHREADED, CoInitializeEx},
        UI::WindowsAndMessaging::*,
    },
    core::w,
};

use super::*;

/// Opens a window whose left half is red. It lives as long as the returned sender.
fn open() -> (HWND, mpsc::Sender<()>) {
    let (send_window, window) = mpsc::channel();
    let (keep, ended) = mpsc::channel::<()>();
    thread::spawn(move || {
        // SAFETY: the window belongs to this thread, and so does everything else here.
        unsafe {
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let window = CreateWindowExW(
                WS_EX_NOACTIVATE,
                w!("STATIC"),
                w!("Pony test"),
                style,
                50,
                50,
                400,
                300,
                None,
                None,
                None,
                None,
            );
            let window = window.unwrap();
            send_window.send(window.0 as isize).unwrap();
            let red = CreateSolidBrush(windows::Win32::Foundation::COLORREF(0x0000_00ff));
            while ended.try_recv() == Err(mpsc::TryRecvError::Empty) {
                let mut message = MSG::default();
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() {
                    DispatchMessageW(&message);
                }
                let canvas = GetDC(Some(window));
                let half = RECT {
                    left: 0,
                    top: 0,
                    right: 190,
                    bottom: 300,
                };
                FillRect(canvas, &half, red);
                ReleaseDC(Some(window), canvas);
                thread::sleep(Duration::from_millis(10));
            }
        }
    });
    (HWND(window.recv().unwrap() as *mut _), keep)
}

#[test]
fn a_picture_shows_what_is_in_the_window_at_its_place() {
    // SAFETY: this thread has not set it up yet.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let (window, _keep) = open();
    thread::sleep(Duration::from_millis(500));
    // It says which way a computer has, because not each of them has both.
    let composed = composed::capture(window).map(|picture| (picture.width, picture.height));
    println!("composed: {composed:?}");
    let picture = capture(window).picture.unwrap();
    assert_eq!((picture.width, picture.height), (400, 300));
    assert_eq!(picture.pixel(100, 150), [255, 0, 0]);
    assert_ne!(picture.pixel(300, 150), [255, 0, 0]);
    assert_eq!(empty_colour(&picture, window), None);
}

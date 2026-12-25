//! Knows whether Windows has switched the screens off, and switches them on.
//!
//! While they are off, Windows shows hardly anything new, and some programs that draw with the
//! graphics card get nothing on the screen at all. Every picture of them then shows what was there
//! before, or only their start screen.

use std::{
    ffi::c_void,
    ptr::null_mut,
    sync::{
        Once,
        atomic::{AtomicU32, Ordering},
    },
    thread::sleep,
    time::{Duration, Instant},
};

use windows::{
    Win32::{
        Foundation::{ERROR_SUCCESS, HANDLE},
        System::Power::{
            DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS, POWERBROADCAST_SETTING,
            PowerSettingRegisterNotification,
        },
        UI::{
            Input::KeyboardAndMouse::{
                INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT, SendInput,
            },
            WindowsAndMessaging::DEVICE_NOTIFY_CALLBACK,
        },
    },
    core::GUID,
};

/// `GUID_CONSOLE_DISPLAY_STATE`
const DISPLAY_STATE: GUID = GUID::from_u128(0x6fe69556_704a_47a0_8f24_c28d936fda47);
const OFF: u32 = 0;
const UNKNOWN: u32 = u32::MAX;
/// How long Windows may take to say how it is.
const ANSWER: Duration = Duration::from_millis(300);
/// How long the screens may take to switch on.
const WAKE: Duration = Duration::from_secs(4);
/// How long programs may take to draw again after that.
const DRAW: Duration = Duration::from_millis(1_000);
const PAUSE: Duration = Duration::from_millis(20);

static STATE: AtomicU32 = AtomicU32::new(UNKNOWN);

/// Whether the screens are off. If Windows does not say it, they count as on.
pub fn is_off() -> bool {
    static ASKED: Once = Once::new();
    ASKED.call_once(|| {
        let mut how = DEVICE_NOTIFY_SUBSCRIBE_PARAMETERS {
            Callback: Some(changed),
            Context: null_mut(),
        };
        let mut handle = null_mut();
        // SAFETY: Windows copies `how`. The function that it names is always there, so this can
        // stay registered until the program ends.
        let asked = unsafe {
            let how = HANDLE((&raw mut how).cast());
            PowerSettingRegisterNotification(
                &DISPLAY_STATE,
                DEVICE_NOTIFY_CALLBACK,
                how,
                &mut handle,
            )
        };
        if asked == ERROR_SUCCESS {
            wait(ANSWER, || STATE.load(Ordering::Relaxed) != UNKNOWN);
        }
    });
    STATE.load(Ordering::Relaxed) == OFF
}

/// Windows calls this at once, and then after each change.
unsafe extern "system" fn changed(_: *const c_void, _: u32, setting: *const c_void) -> u32 {
    // SAFETY: Windows passes this structure for a setting, with a number of 32 bits as its data.
    let state = unsafe {
        let data = &raw const (*setting.cast::<POWERBROADCAST_SETTING>()).Data;
        data.cast::<u32>().read_unaligned()
    };
    STATE.store(state, Ordering::Relaxed);
    ERROR_SUCCESS.0
}

/// Switches the screens on if they are off, and lets programs draw again.
pub fn wake() {
    if !is_off() {
        return;
    }
    // Windows only does this for a person. This moves the mouse by nothing.
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dwFlags: MOUSEEVENTF_MOVE,
                ..Default::default()
            },
        },
    };
    // SAFETY: the size is the one of the structure.
    unsafe { SendInput(&[input], size_of::<INPUT>() as i32) };
    if wait(WAKE, || !is_off()) {
        sleep(DRAW);
    }
}

fn wait(most: Duration, done: impl Fn() -> bool) -> bool {
    let started = Instant::now();
    while !done() {
        if started.elapsed() > most {
            return false;
        }
        sleep(PAUSE);
    }
    true
}

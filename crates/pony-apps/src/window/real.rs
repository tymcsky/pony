//! Uses the real mouse and keyboard, for programs that ignore messages to their window.
//!
//! The window comes to the front for that. Everything goes only to windows of the program that Pony
//! opened, which is checked before each key and click, and not while the person types or moves the
//! mouse. After the next look, the pointer and the window of the person are back in their place.

use std::{
    thread::sleep,
    time::{Duration, Instant},
};

use windows::Win32::{
    Foundation::{HWND, POINT},
    System::SystemInformation::GetTickCount,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

use super::owned::{Owned, area_of};
use crate::{
    Do, Step,
    keys::{Chord, Key},
};

/// How long the person must have done nothing.
const QUIET: u32 = 1_000;
const WAIT_FOR_PERSON: Duration = Duration::from_secs(10);
const TO_FRONT: Duration = Duration::from_millis(700);
const PAUSE: Duration = Duration::from_millis(20);
/// Windows counts the screen in these parts.
const SCREEN: i64 = 65_536;
const NOTCH: i32 = 120;

#[derive(Default)]
pub struct Real {
    before: Option<Before>,
    /// When Windows noticed the last input of Pony.
    own: Option<u32>,
}

/// What the person had before.
struct Before {
    window: isize,
    pointer: POINT,
}

type Done = Result<(), String>;

impl Real {
    /// Takes a step at a point of the window.
    pub fn step(
        &mut self,
        step: &Step,
        window: HWND,
        owned: &Owned,
        at: Option<(i32, i32)>,
        to: Option<(i32, i32)>,
        hold: Duration,
    ) -> Done {
        self.wait_for_person()?;
        self.bring_to_front(window, owned)?;
        let done = Hands { window, owned }.step(step, at, to, hold);
        self.own = last_input();
        done
    }

    fn wait_for_person(&self) -> Done {
        let started = Instant::now();
        loop {
            let last = last_input();
            // SAFETY: this only returns a number.
            let now = unsafe { GetTickCount() };
            let is_quiet = last.is_none_or(|last| now.wrapping_sub(last) >= QUIET);
            if is_quiet || last == self.own {
                return Ok(());
            }
            if started.elapsed() > WAIT_FOR_PERSON {
                return Err(
                    "The person is using the mouse or the keyboard, so nothing was done. Go \
                            on with something else and try it again later, or take the step \
                            without real."
                        .into(),
                );
            }
            sleep(PAUSE * 5);
        }
    }

    fn bring_to_front(&mut self, window: HWND, owned: &Owned) -> Done {
        if self.before.is_none() {
            let mut pointer = POINT::default();
            // SAFETY: `pointer` can be written to.
            let (window, _) = unsafe { (GetForegroundWindow(), GetCursorPos(&mut pointer)) };
            self.before = Some(Before {
                window: window.0 as isize,
                pointer,
            });
        }
        if is_in_front(owned) {
            return Ok(());
        }
        activate(window);
        let started = Instant::now();
        while !is_in_front(owned) {
            if started.elapsed() > TO_FRONT {
                return Err(
                    "Windows does not let the program come to the front, so nothing was \
                            done. The screen may be locked."
                        .into(),
                );
            }
            sleep(PAUSE);
        }
        // The program has to notice it too.
        sleep(PAUSE * 5);
        Ok(())
    }

    /// Gives the pointer and the front back to the person, unless they have moved on themselves.
    pub fn give_back(&mut self, owned: &Owned) {
        let Some(before) = self.before.take() else {
            return;
        };
        if last_input() != self.own.take() || !is_in_front(owned) {
            return;
        }
        // SAFETY: these take any point and any window. If they fail, only the place is another one.
        let _ = unsafe { SetCursorPos(before.pointer.x, before.pointer.y) };
        activate(HWND(before.window as *mut _));
    }
}

/// Moves the mouse and presses keys, but only in windows of the program.
struct Hands<'a> {
    window: HWND,
    owned: &'a Owned,
}

impl Hands<'_> {
    fn step(
        &self,
        step: &Step,
        at: Option<(i32, i32)>,
        to: Option<(i32, i32)>,
        hold: Duration,
    ) -> Done {
        if let Some(at) = at {
            self.move_to(at)?;
        }
        const LEFT: (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) =
            (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP);
        const RIGHT: (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS) =
            (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP);
        match step.action {
            Do::Click => press_button(LEFT, hold),
            Do::RightClick => press_button(RIGHT, hold),
            Do::DoubleClick => press_button(LEFT, hold).and_then(|()| press_button(LEFT, hold)),
            Do::Drag => {
                let (from, to) = at.zip(to).ok_or("This action needs a target.")?;
                self.drag(from, to)
            }
            Do::Scroll => scroll(step.notches()?),
            Do::Type => {
                if at.is_some() {
                    press_button(LEFT, PAUSE)?;
                    sleep(PAUSE * 5);
                }
                self.type_text(step.value.as_deref().unwrap_or_default())
            }
            Do::Press => self.press(&Chord::parse(step.value()?)?, hold),
            _ => Ok(()),
        }
    }

    fn move_to(&self, at: (i32, i32)) -> Done {
        let area = area_of(self.window);
        let point = POINT {
            x: area.left + at.0,
            y: area.top + at.1,
        };
        // SAFETY: these take any point and any window.
        let hit = unsafe { GetAncestor(WindowFromPoint(point), GA_ROOT) };
        if !self.owned.has(hit.0 as isize) {
            return Err(format!(
                "Another window is in front of {},{}, or it is not on the screen. Nothing was done.",
                at.0, at.1
            ));
        }
        // SAFETY: these only return numbers.
        let (left, top, width, height) = unsafe {
            (
                GetSystemMetrics(SM_XVIRTUALSCREEN),
                GetSystemMetrics(SM_YVIRTUALSCREEN),
                GetSystemMetrics(SM_CXVIRTUALSCREEN),
                GetSystemMetrics(SM_CYVIRTUALSCREEN),
            )
        };
        // The middle of a pixel, so that rounding does not lead to the next one.
        let part = |at: i32, size: i32| {
            ((i64::from(at) * 2 + 1) * SCREEN / (i64::from(size.max(1)) * 2)) as i32
        };
        mouse(MOUSEINPUT {
            dx: part(point.x - left, width),
            dy: part(point.y - top, height),
            dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            ..Default::default()
        })?;
        sleep(PAUSE);
        Ok(())
    }

    fn drag(&self, from: (i32, i32), to: (i32, i32)) -> Done {
        const PARTS: i32 = 12;
        button(MOUSEEVENTF_LEFTDOWN)?;
        let between = |from: i32, to: i32, part: i32| from + (to - from) * part / PARTS;
        let moved = (1..=PARTS).try_for_each(|part| {
            self.move_to((between(from.0, to.0, part), between(from.1, to.1, part)))
        });
        // The button must not stay down, whatever happened.
        button(MOUSEEVENTF_LEFTUP).and(moved)
    }

    fn type_text(&self, text: &str) -> Done {
        for unit in text.replace("\r\n", "\n").encode_utf16() {
            self.check_front()?;
            let named = match unit {
                0x0a => Some(VK_RETURN),
                0x09 => Some(VK_TAB),
                _ => None,
            };
            for up in [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP] {
                key(match named {
                    Some(named) => KEYBDINPUT {
                        wVk: named,
                        dwFlags: up,
                        ..Default::default()
                    },
                    None => KEYBDINPUT {
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | up,
                        ..Default::default()
                    },
                })?;
            }
            sleep(Duration::from_millis(3));
        }
        Ok(())
    }

    fn press(&self, chord: &Chord, hold: Duration) -> Done {
        check_chord(chord)?;
        self.check_front()?;
        let codes: Vec<_> = chord.keys.iter().map(|key| key_input(*key)).collect();
        let mut result = codes.iter().try_for_each(|code| key(*code));
        let until = Instant::now() + hold;
        while result.is_ok() && Instant::now() < until {
            sleep(PAUSE.min(hold));
            result = self.check_front();
        }
        // No key may stay down, whatever happened.
        for code in codes.iter().rev() {
            let up = KEYBDINPUT {
                dwFlags: code.dwFlags | KEYEVENTF_KEYUP,
                ..*code
            };
            result = result.and(key(up));
        }
        result
    }

    fn check_front(&self) -> Done {
        match is_in_front(self.owned) {
            true => Ok(()),
            false => Err("Another window came to the front, so Pony stopped.".into()),
        }
    }
}

/// These would reach Windows or another program instead of this one.
fn check_chord(chord: &Chord) -> Done {
    let has = |name: &str| {
        let is = |key: &Key| matches!(key, Key::Named(named) if named.key == name);
        chord.keys.iter().any(is)
    };
    let switches = chord.alt && (has("Tab") || has("Escape")) || chord.ctrl && has("Escape");
    match chord.meta || switches {
        true => Err("This shortcut belongs to Windows and not to the program.".into()),
        false => Ok(()),
    }
}

fn key_input(key: Key) -> KEYBDINPUT {
    let number = key.number();
    let extended = matches!(key, Key::Named(_)) && matches!(number, 33..=40 | 45 | 46);
    // SAFETY: this only looks up a number.
    let scan = unsafe { MapVirtualKeyW(number.into(), MAPVK_VK_TO_VSC) };
    KEYBDINPUT {
        wVk: VIRTUAL_KEY(number),
        wScan: scan as u16,
        dwFlags: match extended {
            true => KEYEVENTF_EXTENDEDKEY,
            false => KEYBD_EVENT_FLAGS(0),
        },
        ..Default::default()
    }
}

fn press_button((down, up): (MOUSE_EVENT_FLAGS, MOUSE_EVENT_FLAGS), hold: Duration) -> Done {
    button(down)?;
    sleep(hold);
    button(up)
}

fn button(flags: MOUSE_EVENT_FLAGS) -> Done {
    mouse(MOUSEINPUT {
        dwFlags: flags,
        ..Default::default()
    })
}

fn scroll(notches: i32) -> Done {
    for _ in 0..notches.abs() {
        mouse(MOUSEINPUT {
            mouseData: (NOTCH * notches.signum()) as u32,
            dwFlags: MOUSEEVENTF_WHEEL,
            ..Default::default()
        })?;
        sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn mouse(input: MOUSEINPUT) -> Done {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: input },
    })
}

fn key(input: KEYBDINPUT) -> Done {
    send(INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 { ki: input },
    })
}

fn send(input: INPUT) -> Done {
    // SAFETY: the size is that of the structure.
    match unsafe { SendInput(&[input], size_of::<INPUT>() as i32) } {
        1 => Ok(()),
        _ => Err("Windows does not let Pony use the mouse and the keyboard now.".into()),
    }
}

fn is_in_front(owned: &Owned) -> bool {
    // SAFETY: this only returns a window.
    owned.has(unsafe { GetForegroundWindow() }.0 as isize)
}

/// Brings a window to the front. Windows only lets a program do so that has just made an input, so
/// this moves the mouse by nothing first.
fn activate(window: HWND) {
    // Whether it worked is checked where it matters.
    let _ = mouse(MOUSEINPUT {
        dwFlags: MOUSEEVENTF_MOVE,
        ..Default::default()
    });
    // SAFETY: this takes any window.
    let _ = unsafe { SetForegroundWindow(window) };
}

/// When the last input came, from anyone.
fn last_input() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: size_of::<LASTINPUTINFO>() as u32,
        dwTime: 0,
    };
    // SAFETY: `info` has its size set and can be written to.
    unsafe { GetLastInputInfo(&mut info) }
        .as_bool()
        .then_some(info.dwTime)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_of_windows_are_not_pressed() {
        let check = |text: &str| check_chord(&Chord::parse(text).unwrap());
        for text in ["Win+R", "Alt+Tab", "Ctrl+Escape", "Ctrl+Shift+Esc"] {
            assert!(check(text).is_err(), "{text}");
        }
        for text in ["Ctrl+A", "Alt+F", "Escape", "w+Shift"] {
            assert_eq!(check(text), Ok(()), "{text}");
        }
    }
}

//! Takes a picture of a window, also if others are in front of it.
//!
//! Windows has two ways. A window can be asked to print itself, which always works, but a program
//! that the graphics card shows directly may then only give an old picture, such as its start screen. What
//! Windows itself puts on the screen is up to date, but cannot always be had, for example while the
//! screen is locked. So this takes both, and prefers the second.

use windows::Win32::{
    Foundation::{HWND, POINT, RECT},
    Graphics::{
        Dwm::{DWMWA_EXTENDED_FRAME_BOUNDS, DwmGetWindowAttribute},
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, ClientToScreen, CreateCompatibleDC,
            CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, SelectObject,
        },
    },
    Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow},
    UI::WindowsAndMessaging::GetClientRect,
};

use super::owned::area_of;
use crate::Picture;

mod composed;

/// Also shows what the graphics card has drawn.
const WITH_CONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
const MAX_SIDE: i32 = 8000;

pub fn capture(window: HWND) -> Option<Picture> {
    let area = area_of(window);
    let (width, height) = (area.right - area.left, area.bottom - area.top);
    if !(1..=MAX_SIDE).contains(&width) || !(1..=MAX_SIDE).contains(&height) {
        return None;
    }
    let printed = print(window, width, height);
    // Without this, the printed picture is still there, so the reason does not matter.
    let Ok(composed) = composed::capture(window) else {
        return printed;
    };
    let (left, top) = shadow_of(window, &area);
    let mut whole = printed.clone().unwrap_or_else(|| Picture {
        width: width as usize,
        height: height as usize,
        rgb: vec![0; width as usize * height as usize * 3],
    });
    whole.lay_over(&composed, left, top);
    // Windows may show nothing of a program while the screen is locked.
    let shows = |picture: &Picture| empty_colour(picture, window).is_none();
    match printed {
        Some(printed) if !shows(&whole) && shows(&printed) => Some(printed),
        _ => Some(whole),
    }
}

/// The colour of what is inside the frame, if there is only one.
pub fn empty_colour(picture: &Picture, window: HWND) -> Option<String> {
    let (mut inside, mut corner) = (RECT::default(), POINT::default());
    // SAFETY: both can be written to, and the functions take any window.
    let known = unsafe {
        GetClientRect(window, &mut inside).is_ok() && ClientToScreen(window, &mut corner).as_bool()
    };
    let area = area_of(window);
    let place = |at: i32| usize::try_from(at).unwrap_or(0);
    let (left, top) = (place(corner.x - area.left), place(corner.y - area.top));
    let columns = left..left + place(inside.right);
    let rows = top..top + place(inside.bottom);
    known
        .then(|| picture.part(columns, rows).only_colour())
        .flatten()
}

/// The size of a window counts an edge that nobody sees. This is how wide it is on the left and at the
/// top.
fn shadow_of(window: HWND, area: &RECT) -> (usize, usize) {
    let mut seen = RECT::default();
    // SAFETY: `seen` has the size that is given, and can be written to.
    let known = unsafe {
        let size = size_of::<RECT>() as u32;
        DwmGetWindowAttribute(
            window,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            (&raw mut seen).cast(),
            size,
        )
    };
    if known.is_err() {
        return (0, 0);
    }
    let place = |at: i32| usize::try_from(at).unwrap_or(0);
    (place(seen.left - area.left), place(seen.top - area.top))
}

/// Asks the window to print itself.
fn print(window: HWND, width: i32, height: i32) -> Option<Picture> {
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
                picture = Some(picture_of(width as usize, height as usize, pixels));
            }
            SelectObject(canvas, old);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(canvas);
        picture
    }
}

/// Takes pixels of four bytes, in the order of Windows.
fn picture_of(width: usize, height: usize, bgrx: &[u8]) -> Picture {
    let rgb = bgrx.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]);
    Picture {
        width,
        height,
        rgb: rgb.collect(),
    }
}

#[cfg(test)]
mod tests;

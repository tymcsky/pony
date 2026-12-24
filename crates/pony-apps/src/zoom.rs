//! Enlarges a part of a picture and writes the points of the app on it, so that a model can read where
//! to click instead of guessing.

use crate::Picture;

/// How much of the app is shown.
const AREA: (usize, usize) = (360, 240);
const SCALE: usize = 3;
/// How far the lines are from each other, in points of the app.
const GRID: usize = 40;
/// Room for the numbers, in pixels of the new picture.
const LEFT: usize = 60;
const TOP: usize = 24;
const PAPER: [u8; 3] = [255, 255, 255];
const INK: [u8; 3] = [0, 0, 0];
/// The size of one dot of a digit.
const DOT: usize = 3;
/// Each digit has five rows of three dots.
const DIGITS: [[u8; 5]; 10] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b010, 0b010, 0b010],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
];

/// The part of a picture around a point, larger and with a grid. The numbers at the lines are points of
/// the whole picture.
pub fn zoom(whole: &Picture, at: (f64, f64)) -> Picture {
    let (columns, rows) = (AREA.0.min(whole.width), AREA.1.min(whole.height));
    // It stays inside, also for a point at the edge or outside.
    let first = |at: f64, shown: usize, all: usize| {
        (at as usize).saturating_sub(shown / 2).min(all - shown)
    };
    let (left, top) = (
        first(at.0, columns, whole.width),
        first(at.1, rows, whole.height),
    );
    let (width, height) = (LEFT + columns * SCALE, TOP + rows * SCALE);
    let mut picture = Picture {
        width,
        height,
        rgb: PAPER.repeat(width * height),
    };
    for y in 0..rows * SCALE {
        for x in 0..columns * SCALE {
            let (from_x, from_y) = (left + x / SCALE, top + y / SCALE);
            let is_line =
                (x % SCALE == 0 && from_x % GRID == 0) || (y % SCALE == 0 && from_y % GRID == 0);
            let colour = whole.pixel(from_x, from_y);
            let colour = if is_line { contrast(colour) } else { colour };
            picture.paint(LEFT + x, TOP + y, colour);
        }
    }
    let lines =
        |first: usize, shown: usize| (first..first + shown).filter(|point| point % GRID == 0);
    for x in lines(left, columns) {
        write(&mut picture, x, LEFT + (x - left) * SCALE + DOT, DOT);
    }
    for y in lines(top, rows) {
        write(&mut picture, y, DOT, TOP + (y - top) * SCALE + DOT);
    }
    picture
}

/// Halfway to black or white, so that a line can be seen everywhere and hides nothing.
fn contrast(colour: [u8; 3]) -> [u8; 3] {
    let is_light = colour.iter().map(|part| u32::from(*part)).sum::<u32>() > 380;
    colour.map(|part| if is_light { part / 2 } else { part / 2 + 127 })
}

/// Writes a number with its upper left corner at a place. What does not fit is left out.
fn write(picture: &mut Picture, number: usize, left: usize, top: usize) {
    for (place, digit) in number.to_string().bytes().enumerate() {
        let left = left + place * 4 * DOT;
        for (row, dots) in DIGITS[usize::from(digit - b'0')].iter().enumerate() {
            for column in (0..3).filter(|column| dots >> (2 - column) & 1 == 1) {
                for part in 0..DOT * DOT {
                    let (x, y) = (column * DOT + part % DOT, row * DOT + part / DOT);
                    picture.paint(left + x, top + y, INK);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture in which the colour says where a pixel is.
    fn map(width: usize, height: usize) -> Picture {
        let points = (0..width * height).map(|i| (i % width, i / width));
        let rgb = points.flat_map(|(x, y)| [(x / 8) as u8, (y / 8) as u8, 200]);
        Picture {
            width,
            height,
            rgb: rgb.collect(),
        }
    }

    #[test]
    fn a_point_is_shown_larger_with_its_surroundings() {
        let whole = map(1600, 900);
        let near = zoom(&whole, (800.0, 450.0));
        assert_eq!((near.width, near.height), (LEFT + 1080, TOP + 720));
        // The area begins at 620,330. The middle of the pixel at 701,451 is no line.
        let shown = near.pixel(LEFT + 81 * SCALE + 1, TOP + 121 * SCALE + 1);
        assert_eq!(shown, whole.pixel(701, 451));
        // The line of 640 is there, and a number stands above it.
        let line = near.pixel(LEFT + 20 * SCALE, TOP + 5 * SCALE + 1);
        assert_eq!(line, contrast(whole.pixel(640, 335)));
        let above = (0..40).flat_map(|x| (0..TOP).map(move |y| (x, y)));
        let ink = above.filter(|(x, y)| near.pixel(LEFT + 20 * SCALE + x, *y) == INK);
        assert!(ink.count() > 50);
    }

    #[test]
    fn a_point_at_the_edge_and_a_small_picture_work_too() {
        let whole = map(1600, 900);
        for at in [(0.0, 0.0), (1599.0, 899.0), (-5.0, 9000.0)] {
            assert_eq!(zoom(&whole, at).width, LEFT + 1080);
        }
        let small = zoom(&map(100, 50), (20.0, 20.0));
        assert_eq!((small.width, small.height), (LEFT + 300, TOP + 150));
    }
}

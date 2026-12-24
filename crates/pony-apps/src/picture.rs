//! Describes a picture in words, for models that cannot see it.

use std::collections::HashMap;

/// A picture with three bytes for each pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Picture {
    pub width: usize,
    pub height: usize,
    pub rgb: Vec<u8>,
}

/// How far a colour has to move before a pixel counts as changed.
const CHANGE: i32 = 24;
const AREAS: usize = 3;

impl Picture {
    pub fn from_png(bytes: &[u8]) -> Result<Self, String> {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        decoder.set_transformations(png::Transformations::normalize_to_color8());
        let mut reader = decoder.read_info().map_err(|error| error.to_string())?;
        let size = reader
            .output_buffer_size()
            .ok_or("The picture is too large.")?;
        let mut data = vec![0; size];
        let info = reader.next_frame(&mut data).map_err(|e| e.to_string())?;
        data.truncate(info.buffer_size());
        let rgb = match info.color_type {
            png::ColorType::Rgb => data,
            png::ColorType::Rgba => data
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
            png::ColorType::Grayscale => data.iter().flat_map(|g| [*g; 3]).collect(),
            other => return Err(format!("Unexpected colours: {other:?}")),
        };
        Ok(Picture {
            width: info.width as usize,
            height: info.height as usize,
            rgb,
        })
    }

    pub fn to_png(&self) -> Result<Vec<u8>, String> {
        let mut bytes = Vec::new();
        let (width, height) = (self.width as u32, self.height as u32);
        let mut encoder = png::Encoder::new(&mut bytes, width, height);
        encoder.set_color(png::ColorType::Rgb);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        let written = writer.write_image_data(&self.rgb);
        written.map_err(|error| error.to_string())?;
        writer.finish().map_err(|error| error.to_string())?;
        Ok(bytes)
    }

    /// A smaller copy that is at most this wide. It takes single pixels, which is enough here.
    pub fn shrink(&self, width: usize) -> Self {
        let step = self.width.div_ceil(width.max(1)).max(1);
        let (columns, rows) = (self.width / step, self.height / step);
        let mut rgb = Vec::with_capacity(columns * rows * 3);
        for y in 0..rows {
            for x in 0..columns {
                rgb.extend(self.pixel(x * step, y * step));
            }
        }
        Picture {
            width: columns,
            height: rows,
            rgb,
        }
    }

    /// Draws a ring around a point. The point itself stays as it is, so that one can see what is there.
    pub fn mark(&mut self, at: (f64, f64)) {
        const REACH: i32 = 16;
        for down in -REACH..=REACH {
            for right in -REACH..=REACH {
                let colour = match f64::from(right).hypot(f64::from(down)) {
                    12.0..15.0 => [255, 0, 255],
                    // It can be seen on every background.
                    10.5..16.0 => [255, 255, 255],
                    _ => continue,
                };
                let (x, y) = (at.0 as i32 + right, at.1 as i32 + down);
                let (Ok(x), Ok(y)) = (usize::try_from(x), usize::try_from(y)) else {
                    continue;
                };
                self.paint(x, y, colour);
            }
        }
    }

    /// A part of the picture. What is outside of it is left out.
    #[cfg(any(windows, test))]
    pub(crate) fn part(
        &self,
        columns: std::ops::Range<usize>,
        rows: std::ops::Range<usize>,
    ) -> Self {
        let columns = columns.start.min(self.width)..columns.end.min(self.width);
        let rows = rows.start.min(self.height)..rows.end.min(self.height);
        let (width, height) = (columns.len(), rows.len());
        let points = rows.flat_map(|y| columns.clone().map(move |x| (x, y)));
        Picture {
            width,
            height,
            rgb: points.flat_map(|(x, y)| self.pixel(x, y)).collect(),
        }
    }

    /// Lays another picture over this one, with its corner at a place.
    #[cfg(any(windows, test))]
    pub(crate) fn lay_over(&mut self, other: &Self, left: usize, top: usize) {
        for y in 0..other.height {
            for x in 0..other.width {
                self.paint(left + x, top + y, other.pixel(x, y));
            }
        }
    }

    /// Sets a pixel, if it is inside.
    pub(crate) fn paint(&mut self, x: usize, y: usize, colour: [u8; 3]) {
        if x < self.width && y < self.height {
            let at = (y * self.width + x) * 3;
            self.rgb[at..at + 3].copy_from_slice(&colour);
        }
    }

    pub(crate) fn pixel(&self, x: usize, y: usize) -> [u8; 3] {
        let at = (y * self.width + x) * 3;
        [self.rgb[at], self.rgb[at + 1], self.rgb[at + 2]]
    }

    fn pixels(&self) -> impl Iterator<Item = [u8; 3]> {
        self.rgb.chunks_exact(3).map(|p| [p[0], p[1], p[2]])
    }

    /// The colour of the whole picture, if there is only one.
    pub fn only_colour(&self) -> Option<String> {
        let first = self.pixels().next()?;
        let same = self.pixels().filter(|pixel| !differs(*pixel, first, 6));
        let total = self.width * self.height;
        (same.count() * 1000 >= total * 998).then(|| {
            format!(
                "{} (#{:02x}{:02x}{:02x})",
                name(first),
                first[0],
                first[1],
                first[2]
            )
        })
    }

    /// How much of the picture is not as it was, in percent. `None` if the size is different.
    pub fn changed(&self, before: &Self) -> Option<f64> {
        if (self.width, self.height) != (before.width, before.height) || self.rgb.is_empty() {
            return None;
        }
        let pairs = self.pixels().zip(before.pixels());
        let changed = pairs.filter(|(a, b)| differs(*a, *b, CHANGE)).count();
        Some(changed as f64 * 100.0 / (self.width * self.height) as f64)
    }

    /// The main colours, and which one is where.
    pub fn describe(&self) -> String {
        if let Some(colour) = self.only_colour() {
            return format!("The whole picture is one colour: {colour}.");
        }
        let shares = ranked(self.pixels());
        let total = (self.width * self.height).max(1);
        let shares: Vec<_> = shares
            .iter()
            .map(|(name, count)| (name, count * 100 / total))
            .filter(|(_, percent)| *percent > 0)
            .take(5)
            .map(|(name, percent)| format!("{name} {percent}%"))
            .collect();
        let rows = (0..AREAS).map(|row| {
            let columns = (0..AREAS).map(|column| self.area(row, column));
            columns.collect::<Vec<_>>().join(", ")
        });
        let rows: Vec<_> = rows.collect();
        format!(
            "Colours: {}. Main colour by area, from left to right: top: {}; middle: {}; bottom: {}.",
            shares.join(", "),
            rows[0],
            rows[1],
            rows[2]
        )
    }

    fn area(&self, row: usize, column: usize) -> &'static str {
        let range = |index: usize, len: usize| index * len / AREAS..(index + 1) * len / AREAS;
        let columns = range(column, self.width);
        let pixels = range(row, self.height)
            .flat_map(|y| columns.clone().map(move |x| (x, y)))
            .map(|(x, y)| self.pixel(x, y));
        ranked(pixels).first().map_or("nothing", |(name, _)| name)
    }
}

fn ranked(pixels: impl Iterator<Item = [u8; 3]>) -> Vec<(&'static str, usize)> {
    let mut counts: HashMap<&'static str, usize> = HashMap::new();
    for pixel in pixels {
        *counts.entry(name(pixel)).or_default() += 1;
    }
    let mut counts: Vec<_> = counts.into_iter().collect();
    counts.sort_by_key(|(name, count)| (std::cmp::Reverse(*count), *name));
    counts
}

fn differs(a: [u8; 3], b: [u8; 3], by: i32) -> bool {
    a.iter()
        .zip(b)
        .any(|(a, b)| (i32::from(*a) - i32::from(b)).abs() > by)
}

/// What a person would call the colour.
fn name([r, g, b]: [u8; 3]) -> &'static str {
    let (r, g, b) = (i32::from(r), i32::from(g), i32::from(b));
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let (light, spread) = ((max + min) / 2, max - min);
    if max < 28 {
        return "black";
    }
    if spread < 22 || spread * 8 < max {
        return match light {
            0..64 => "dark grey",
            64..150 => "grey",
            150..235 => "light grey",
            _ => "white",
        };
    }
    let hue = match max {
        _ if max == r => (g - b) * 60 / spread,
        _ if max == g => (b - r) * 60 / spread + 120,
        _ => (r - g) * 60 / spread + 240,
    };
    let names = match hue.rem_euclid(360) {
        0..16 | 345.. => ["dark red", "red", "pink"],
        16..42 => ["brown", "orange", "light orange"],
        42..68 => ["olive", "yellow", "light yellow"],
        68..165 => ["dark green", "green", "light green"],
        165..198 => ["dark cyan", "cyan", "light cyan"],
        198..258 => ["dark blue", "blue", "light blue"],
        258..295 => ["dark purple", "purple", "light purple"],
        _ => ["dark pink", "pink", "light pink"],
    };
    match light {
        0..80 => names[0],
        80..190 => names[1],
        _ => names[2],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn painted(colour: impl Fn(usize, usize) -> [u8; 3]) -> Picture {
        let (width, height) = (30, 30);
        let rgb = (0..width * height)
            .flat_map(|i| colour(i % width, i / width))
            .collect();
        Picture { width, height, rgb }
    }

    #[test]
    fn an_empty_picture_is_noticed() {
        let empty = painted(|_, _| [0, 0, 0]);
        assert_eq!(empty.only_colour().as_deref(), Some("black (#000000)"));
        assert!(empty.describe().contains("one colour"));
    }

    #[test]
    fn colours_and_changes_are_described() {
        let half = |x, y: usize| [[90, 160, 250], [40, 160, 60]][usize::from(x < 99 && y >= 15)];
        let field = painted(half);
        let text = field.describe();
        assert!(
            text.contains("blue 50%") && text.contains("green 50%"),
            "{text}"
        );
        assert!(text.contains("bottom: green, green, green"), "{text}");
        let enemy = painted(|x, y| if x < 3 { [255, 0, 0] } else { half(x, y) });
        assert_eq!(enemy.changed(&field), Some(10.0));
        assert_eq!(field.changed(&field.shrink(10)), None);
    }

    #[test]
    fn a_mark_leaves_the_point_itself_visible() {
        let mut picture = painted(|_, _| [0, 0, 0]);
        picture.mark((15.0, 15.0));
        assert_eq!(picture.pixel(15, 15), [0, 0, 0]);
        assert_eq!(picture.pixel(28, 15), [255, 0, 255]);
        // Marks at the edge and outside are cut off.
        picture.mark((0.0, 29.0));
        picture.mark((-5.0, 900.0));
    }

    #[test]
    fn parts_are_taken_out_and_laid_over() {
        let picture = painted(|x, y| [x as u8, y as u8, 7]);
        let part = picture.part(10..14, 25..99);
        assert_eq!((part.width, part.height), (4, 5));
        assert_eq!(part.pixel(1, 2), [11, 27, 7]);
        let mut empty = painted(|_, _| [0, 0, 0]);
        empty.lay_over(&part, 28, 0);
        assert_eq!(empty.pixel(29, 2), [11, 27, 7]);
        assert_eq!(empty.pixel(27, 2), [0, 0, 0]);
    }

    #[test]
    fn png_goes_both_ways() {
        let picture = painted(|x, y| [x as u8, y as u8, 7]);
        let png = picture.to_png().unwrap();
        assert_eq!(Picture::from_png(&png).unwrap(), picture);
    }
}

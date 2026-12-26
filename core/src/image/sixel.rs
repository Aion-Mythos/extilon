// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads Sixel pictures, the format of DEC's VT340 that `DCS q` carries.
//!
//! A sixel is a column of six pixels, written as one character from `?` to `~`
//! whose bits say which of the six are set, the lowest bit at the top. The
//! picture is drawn in bands of six rows, one colour at a time:
//!
//! - `#n` picks colour register `n`, and `#n;2;r;g;b` or `#n;1;h;l;s` sets it
//!   first, in percent.
//! - `!n` repeats the next sixel `n` times.
//! - `$` goes back to the start of the band, to draw it in another colour.
//! - `-` starts the next band.
//! - `"a;b;w;h` gives the size, so the picture need not grow while it is read.

use super::{MAX_PIXELS, Picture};

/// Colour registers. Programs that convert photos use up to 256.
const REGISTERS: usize = 1024;

/// Longest side of a picture, in pixels.
const MAX_SIDE: usize = 8192;

/// The VT340's first 16 colours, in percent, for programs that use them
/// without setting them.
const VT340: [[u8; 3]; 16] = [
    [0, 0, 0],
    [20, 20, 80],
    [80, 13, 13],
    [20, 80, 20],
    [80, 20, 80],
    [20, 80, 80],
    [80, 80, 20],
    [53, 53, 53],
    [26, 26, 26],
    [33, 33, 60],
    [60, 26, 26],
    [33, 60, 33],
    [60, 33, 60],
    [33, 60, 60],
    [60, 60, 33],
    [80, 80, 80],
];

/// The picture as it is drawn, which grows when a sixel lands outside it.
struct Canvas {
    width: usize,
    height: usize,
    /// RGBA. Pixels that no sixel sets stay transparent, so the terminal's
    /// background shows there.
    rgba: Vec<u8>,
}

impl Canvas {
    fn set(&mut self, x: usize, y: usize, color: [u8; 4]) -> bool {
        if x >= self.width || y >= self.height {
            let (width, height) = (self.width.max(x + 1), self.height.max(y + 1));
            if width.saturating_mul(height) > MAX_PIXELS {
                return false;
            }
            // Grows by more than needed, so that a picture without a size is
            // not copied for every new column.
            let width = if x >= self.width { (width * 2).max(64) } else { self.width };
            let height = if y >= self.height { height + 6 * 16 } else { self.height };
            let (width, height) = shrink_to_limit(width, height, x + 1, y + 1);
            let mut rgba = vec![0; width * height * 4];
            for row in 0..self.height {
                let old = &self.rgba[row * self.width * 4..(row + 1) * self.width * 4];
                rgba[row * width * 4..row * width * 4 + old.len()].copy_from_slice(old);
            }
            (self.width, self.height, self.rgba) = (width, height, rgba);
        }
        let at = (y * self.width + x) * 4;
        self.rgba[at..at + 4].copy_from_slice(&color);
        true
    }
}

/// Keeps a grown canvas within [`MAX_PIXELS`], giving up spare room first.
fn shrink_to_limit(width: usize, height: usize, need_w: usize, need_h: usize) -> (usize, usize) {
    if width * height <= MAX_PIXELS {
        (width, height)
    } else if need_w * height <= MAX_PIXELS {
        (need_w, height)
    } else {
        (need_w, need_h)
    }
}

/// Reads the data of `DCS q`, after the `q`. Returns `None` for an empty or
/// oversized picture.
pub fn decode(data: &[u8]) -> Option<Picture> {
    let mut registers = vec![[0_u8, 0, 0, 255]; REGISTERS];
    for (slot, rgb) in registers.iter_mut().zip(VT340) {
        *slot = [percent(rgb[0]), percent(rgb[1]), percent(rgb[2]), 255];
    }
    let mut canvas = Canvas { width: 0, height: 0, rgba: Vec::new() };
    // The real size: the canvas may have grown further.
    let (mut used_w, mut used_h) = (0, 0);
    let (mut x, mut band) = (0_usize, 0_usize);
    let mut color = registers[0];
    let mut bytes = data.iter().copied().peekable();

    let mut declared = (0, 0);

    while let Some(byte) = bytes.next() {
        let repeat = match byte {
            b'"' => {
                let values = numbers(&mut bytes);
                if let [_, _, width, height] = values[..] {
                    let (width, height) = (width as usize, height as usize);
                    if width.saturating_mul(height) <= MAX_PIXELS && canvas.width == 0 {
                        canvas = Canvas { width, height, rgba: vec![0; width * height * 4] };
                        declared = (width, height);
                    }
                }
                continue;
            }
            b'#' => {
                let values = numbers(&mut bytes);
                let slot = values[0] as usize % REGISTERS;
                match values[..] {
                    [_, 1, h, l, s] => registers[slot] = hls(h, l, s),
                    [_, 2, r, g, b] => {
                        let channel = |v: u32| percent(v.min(100) as u8);
                        registers[slot] = [channel(r), channel(g), channel(b), 255];
                    }
                    _ => {}
                }
                color = registers[slot];
                continue;
            }
            b'!' => {
                let count = numbers(&mut bytes)[0].max(1) as usize;
                if let Some(sixel @ b'?'..=b'~') = bytes.next()
                    && !draw(
                        &mut canvas,
                        &mut x,
                        band,
                        sixel,
                        count,
                        color,
                        &mut used_w,
                        &mut used_h,
                    )
                {
                    return None;
                }
                continue;
            }
            b'$' => {
                x = 0;
                continue;
            }
            b'-' => {
                x = 0;
                band += 1;
                continue;
            }
            b'?'..=b'~' => 1,
            _ => continue,
        };
        if !draw(&mut canvas, &mut x, band, byte, repeat, color, &mut used_w, &mut used_h) {
            return None;
        }
    }
    if used_w == 0 || used_h == 0 {
        return None;
    }
    // The size the program gave, or as far as it drew if that is further.
    let width = used_w.max(declared.0).min(canvas.width);
    let height = used_h.max(declared.1).min(canvas.height);
    let mut rgba = Vec::with_capacity(width * height * 4);
    for row in 0..height {
        let start = row * canvas.width * 4;
        rgba.extend_from_slice(&canvas.rgba[start..start + width * 4]);
    }
    Some(Picture { width: width as u32, height: height as u32, rgba })
}

/// Numbers separated by `;`, as after `#`, `!` and `"`. There is always at
/// least one, which is 0 if none was given.
fn numbers(bytes: &mut std::iter::Peekable<impl Iterator<Item = u8>>) -> Vec<u32> {
    let mut values = vec![0_u32];
    while let Some(&byte) = bytes.peek() {
        match byte {
            b'0'..=b'9' => {
                let last = values.last_mut().expect("never empty");
                *last = last.saturating_mul(10).saturating_add(u32::from(byte - b'0'));
            }
            b';' if values.len() < 8 => values.push(0),
            b';' => {}
            _ => break,
        }
        bytes.next();
    }
    values
}

/// Draws one sixel `count` times. Returns false if the picture got too big.
#[allow(clippy::too_many_arguments, reason = "the decoder's state, kept in plain locals")]
fn draw(
    canvas: &mut Canvas,
    x: &mut usize,
    band: usize,
    sixel: u8,
    count: usize,
    color: [u8; 4],
    used_w: &mut usize,
    used_h: &mut usize,
) -> bool {
    let bits = sixel - b'?';
    if *x + count > MAX_SIDE || band * 6 + 6 > MAX_SIDE {
        return false;
    }
    if bits != 0 {
        for column in *x..*x + count {
            for bit in 0..6 {
                if bits >> bit & 1 == 1 {
                    let y = band * 6 + bit;
                    if !canvas.set(column, y, color) {
                        return false;
                    }
                    *used_h = (*used_h).max(y + 1);
                }
            }
        }
        *used_w = (*used_w).max(*x + count);
    }
    *x += count;
    true
}

fn percent(value: u8) -> u8 {
    ((u16::from(value) * 255 + 50) / 100) as u8
}

/// DEC's HLS, where blue is at 0 degrees and red at 120, as opposed to the
/// usual HSL with red at 0.
fn hls(hue: u32, lightness: u32, saturation: u32) -> [u8; 4] {
    let h = ((hue + 240) % 360) as f32 / 360.0;
    let (l, s) = (lightness.min(100) as f32 / 100.0, saturation.min(100) as f32 / 100.0);
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        let v = if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        };
        (v * 255.0).round() as u8
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0), 255]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(picture: &Picture, x: usize, y: usize) -> [u8; 4] {
        let at = (y * picture.width as usize + x) * 4;
        picture.rgba[at..at + 4].try_into().expect("4 bytes")
    }

    #[test]
    fn draws_bands_colours_and_repeats() {
        // Red over the first 3 columns of band one, then blue below it.
        let picture = decode(b"#1;2;100;0;0#2;2;0;0;100#1!3~-#2@").expect("a picture");
        assert_eq!((picture.width, picture.height), (3, 7));
        assert_eq!(at(&picture, 2, 5), [255, 0, 0, 255]);
        assert_eq!(at(&picture, 0, 6), [0, 0, 255, 255]);
        // Not drawn: the background shows.
        assert_eq!(at(&picture, 1, 6), [0, 0, 0, 0]);
    }

    #[test]
    fn carriage_return_draws_over_the_same_band() {
        let picture = decode(b"#1;2;100;0;0??~$#2;2;0;100;0~").expect("a picture");
        assert_eq!(at(&picture, 0, 0), [0, 255, 0, 255]);
        assert_eq!(at(&picture, 2, 0), [255, 0, 0, 255]);
    }

    #[test]
    fn the_size_comes_from_the_raster_attributes() {
        let picture = decode(b"\"1;1;4;2#0@").expect("a picture");
        assert_eq!((picture.width, picture.height), (4, 2));
    }

    #[test]
    fn hls_red_is_at_120_degrees() {
        assert_eq!(hls(120, 50, 100), [255, 0, 0, 255]);
        assert_eq!(hls(0, 50, 100), [0, 0, 255, 255]);
    }

    #[test]
    fn nothing_drawn_is_no_picture() {
        assert!(decode(b"#1;2;0;0;0").is_none());
        assert!(decode(b"!99999999~").is_none());
    }
}

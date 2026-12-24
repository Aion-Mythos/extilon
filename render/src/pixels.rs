// SPDX-License-Identifier: GPL-3.0-or-later
//! Small pictures: glyphs, box-drawing characters and image tiles.

/// Bytes per pixel.
const BPP: usize = 4;

/// A picture in RGBA with premultiplied alpha.
///
/// Glyphs in the text colour are stored as white, so that only their alpha
/// matters. Emoji and images are `colored` and drawn as they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pixels {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) colored: bool,
    pub(crate) data: Vec<u8>,
}

impl Pixels {
    /// A transparent picture.
    pub(crate) fn new(width: u32, height: u32, colored: bool) -> Self {
        Self { width, height, colored, data: vec![0; width as usize * height as usize * BPP] }
    }

    /// A one-colour picture from a function that gives the coverage, 0 to 1.
    pub(crate) fn from_fn(width: u32, height: u32, coverage: impl Fn(u32, u32) -> f32) -> Self {
        let mut pixels = Self::new(width, height, false);
        for y in 0..height {
            for x in 0..width {
                pixels.set_mask(x, y, (coverage(x, y).clamp(0.0, 1.0) * 255.0).round() as u8);
            }
        }
        pixels
    }

    /// From FreeType's 8-bit coverage. `rows` may be longer than `width`.
    pub(crate) fn from_mask<'a>(
        width: u32,
        height: u32,
        rows: impl Iterator<Item = &'a [u8]>,
    ) -> Self {
        let mut pixels = Self::new(width, height, false);
        for (y, row) in (0..height).zip(rows) {
            for (x, alpha) in (0..width).zip(row) {
                pixels.set_mask(x, y, *alpha);
            }
        }
        pixels
    }

    /// From FreeType's 1-bit coverage, used by old bitmap fonts.
    pub(crate) fn from_bits<'a>(
        width: u32,
        height: u32,
        rows: impl Iterator<Item = &'a [u8]>,
    ) -> Self {
        let mut pixels = Self::new(width, height, false);
        for (y, row) in (0..height).zip(rows) {
            for x in 0..width {
                let bit = row[x as usize / 8] >> (7 - x % 8) & 1;
                pixels.set_mask(x, y, bit * 255);
            }
        }
        pixels
    }

    /// From FreeType's colour pictures, which have premultiplied alpha too.
    pub(crate) fn from_bgra<'a>(
        width: u32,
        height: u32,
        rows: impl Iterator<Item = &'a [u8]>,
    ) -> Self {
        let mut data = Vec::with_capacity(width as usize * height as usize * BPP);
        for row in rows.take(height as usize) {
            for bgra in row[..width as usize * BPP].as_chunks::<BPP>().0 {
                data.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]);
            }
        }
        Self { width, height, colored: true, data }
    }

    fn offset(&self, x: u32, y: u32) -> usize {
        (y as usize * self.width as usize + x as usize) * BPP
    }

    fn set_mask(&mut self, x: u32, y: u32, alpha: u8) {
        let at = self.offset(x, y);
        self.data[at..at + BPP].fill(alpha);
    }

    /// One row of bytes.
    pub(crate) fn row(&self, y: u32) -> &[u8] {
        let start = self.offset(0, y);
        &self.data[start..start + self.width as usize * BPP]
    }

    /// Draws `other` on top, at an offset that must leave it fully inside.
    pub(crate) fn blend(&mut self, other: &Self, left: u32, top: u32) {
        for y in 0..other.height {
            let start = self.offset(left, top + y);
            let target = &mut self.data[start..start + other.width as usize * BPP];
            for (under, over) in
                target.as_chunks_mut::<BPP>().0.iter_mut().zip(other.row(y).as_chunks::<BPP>().0)
            {
                let keep = 255 - u16::from(over[3]);
                for (a, b) in under.iter_mut().zip(over) {
                    *a = (u16::from(*b) + u16::from(*a) * keep / 255).min(255) as u8;
                }
            }
        }
    }

    /// Cuts out a part. What lies beyond the edge is transparent.
    pub(crate) fn crop(&self, left: u32, top: u32, width: u32, height: u32) -> Self {
        let mut out = Self::new(width, height, self.colored);
        let count = self.width.saturating_sub(left).min(width) as usize * BPP;
        for y in 0..self.height.saturating_sub(top).min(height) {
            let (from, to) = (self.offset(left, top + y), out.offset(0, y));
            out.data[to..to + count].copy_from_slice(&self.data[from..from + count]);
        }
        out
    }

    /// Scales down to fit into a box, keeping the proportions. Every new pixel
    /// is the average of the area it covers, which stays sharp at small sizes.
    pub(crate) fn fit(&self, box_width: u32, box_height: u32) -> Option<Self> {
        let scale =
            (box_width as f32 / self.width as f32).min(box_height as f32 / self.height as f32);
        let width = (self.width as f32 * scale).floor().min(box_width as f32) as u32;
        let height = (self.height as f32 * scale).floor().min(box_height as f32) as u32;
        if width == 0 || height == 0 {
            return None;
        }
        // The source range that pixel `i` of `count` covers, never empty.
        let span = |i: u32, count: u32, size: u32| {
            let start = i * size / count;
            start..((i + 1) * size).div_ceil(count).clamp(start + 1, size)
        };
        let mut out = Self::new(width, height, self.colored);
        for y in 0..height {
            for x in 0..width {
                let mut sum = [0_u32; BPP];
                let mut area = 0;
                for sy in span(y, height, self.height) {
                    for sx in span(x, width, self.width) {
                        let at = self.offset(sx, sy);
                        sum.iter_mut().zip(&self.data[at..]).for_each(|(s, v)| *s += u32::from(*v));
                        area += 1;
                    }
                }
                let at = out.offset(x, y);
                out.data[at..].iter_mut().zip(sum).for_each(|(v, s)| *v = (s / area) as u8);
            }
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_keeps_proportions_and_colour() {
        let red = Pixels { data: [255, 0, 0, 255].repeat(100 * 50), ..Pixels::new(100, 50, true) };
        let small = red.fit(20, 20).expect("not empty");
        assert_eq!((small.width, small.height), (20, 10));
        assert!(small.data.chunks(4).all(|p| p == [255, 0, 0, 255]));
        assert_eq!(red.fit(1, 0), None);
    }

    #[test]
    fn cropping_past_the_edge_is_transparent() {
        let full = Pixels::from_fn(3, 3, |_, _| 1.0);
        let corner = full.crop(2, 2, 2, 2);
        assert_eq!(corner.row(0), [255, 255, 255, 255, 0, 0, 0, 0]);
        assert_eq!(corner.row(1), [0; 8]);
    }

    #[test]
    fn blending_respects_alpha() {
        let mut base = Pixels::from_fn(1, 1, |_, _| 1.0);
        base.blend(&Pixels::new(1, 1, false), 0, 0);
        assert_eq!(base.data, [255; 4]);
    }
}

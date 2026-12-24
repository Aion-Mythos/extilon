// SPDX-License-Identifier: GPL-3.0-or-later
//! Draws lines, blocks and braille dots without a font.
//!
//! Borders and graphs only look right if neighbouring cells touch exactly.
//! Font glyphs rarely do, because their size does not match the cell.

use crate::fonts::Metrics;
use crate::pixels::Pixels;

/// Arms of U+2500 to U+257F: up, right, down, left, each 0 for none, 1 for
/// light and 2 for heavy. Dashes, double lines, arcs and diagonals are `....`
/// here, because they are drawn elsewhere or left to the font.
const LINES: &[u8] = b"\
    0101020210102020................................0110021001200220\
    0011001200210022110012002100220010011002200120021110121021101120\
    2120221012202220101110122011102120212012102220220111011202110212\
    0121012202210222110111021201120221012102220122021111111212111212\
    2111112121212112221111221221221212222122222122220000000000000000\
    ................................................................\
    ................................................................\
    ................000110000100001000022000020000200201102001022010";

/// Draws `ch`, or returns `None` if it is better left to the font.
pub(crate) fn draw(ch: char, metrics: &Metrics) -> Option<Pixels> {
    let cell = Canvas::new(metrics);
    match ch {
        '\u{256d}'..='\u{2570}' => Some(cell.arc(ch)),
        '\u{2500}'..='\u{257f}' => cell.lines(ch),
        '\u{2580}'..='\u{259f}' => cell.block(ch),
        '\u{2800}'..='\u{28ff}' => Some(cell.braille(ch)),
        _ => None,
    }
}

/// The cell being drawn on, in pixels.
struct Canvas {
    width: u32,
    height: u32,
    light: u32,
}

impl Canvas {
    fn new(metrics: &Metrics) -> Self {
        Self { width: metrics.cell_width, height: metrics.cell_height, light: metrics.line_width }
    }

    fn fill(&self, inside: impl Fn(u32, u32) -> bool) -> Pixels {
        Pixels::from_fn(self.width, self.height, |x, y| if inside(x, y) { 1.0 } else { 0.0 })
    }

    /// The pixels that a line of this weight covers across its direction.
    fn stroke(&self, size: u32, weight: u8) -> std::ops::Range<u32> {
        let thickness = (self.light * u32::from(weight)).min(size);
        let start = (size - thickness) / 2;
        start..start + thickness
    }

    fn lines(&self, ch: char) -> Option<Pixels> {
        let start = (ch as usize - 0x2500) * 4;
        let arms = LINES.get(start..start + 4)?;
        if arms.contains(&b'.') || arms == b"0000" {
            return None;
        }
        let [up, right, down, left] = [0, 1, 2, 3].map(|i| arms[i] - b'0');
        // Arms reach across the middle, so that corners have no notch.
        let across = self.stroke(self.width, up.max(down).max(1));
        let along = self.stroke(self.height, left.max(right).max(1));
        Some(self.fill(|x, y| {
            up > 0 && self.stroke(self.width, up).contains(&x) && y < along.end
                || down > 0 && self.stroke(self.width, down).contains(&x) && y >= along.start
                || left > 0 && self.stroke(self.height, left).contains(&y) && x < across.end
                || right > 0 && self.stroke(self.height, right).contains(&y) && x >= across.start
        }))
    }

    /// Rounded corners: a quarter circle with straight ends.
    fn arc(&self, ch: char) -> Pixels {
        let (opens_right, opens_down) = match ch {
            '╭' => (true, true),
            '╮' => (false, true),
            '╯' => (false, false),
            _ => (true, false),
        };
        let half = self.light as f32 / 2.0;
        // The same centre line that `stroke` gives, so that arcs meet lines.
        let line_x = self.stroke(self.width, 1).start as f32 + half;
        let line_y = self.stroke(self.height, 1).start as f32 + half;
        let radius = (self.width as f32 / 2.0).min(self.height as f32 / 2.0);
        let (dir_x, dir_y) =
            (if opens_right { 1.0 } else { -1.0 }, if opens_down { 1.0 } else { -1.0 });
        Pixels::from_fn(self.width, self.height, |x, y| {
            // Distances from the corner, positive towards the open sides.
            let dx = (x as f32 + 0.5 - line_x) * dir_x;
            let dy = (y as f32 + 0.5 - line_y) * dir_y;
            let distance = if dx < radius && dy < radius {
                (dx - radius).hypot(dy - radius) - radius
            } else if dx >= radius {
                dy
            } else {
                dx
            };
            half + 0.5 - distance.abs()
        })
    }

    fn block(&self, ch: char) -> Option<Pixels> {
        let (w, h) = (self.width, self.height);
        // Eighths, rounded, measured from the edge that the block grows from.
        let eighths = |size: u32, n: u32| (size * n + 4) / 8;
        Some(match ch {
            '▀' => self.fill(|_, y| y < eighths(h, 4)),
            // ▁ to █ grow upwards.
            '▁'..='█' => {
                let top = h - eighths(h, ch as u32 - 0x2580);
                self.fill(|_, y| y >= top)
            }
            // ▉ to ▏ shrink towards the left.
            '▉'..='▏' => {
                let right = eighths(w, 0x2590 - ch as u32);
                self.fill(|x, _| x < right)
            }
            '▐' => self.fill(|x, _| x >= eighths(w, 4)),
            '░' | '▒' | '▓' => {
                let shade = (ch as u32 - 0x2590) as f32 / 4.0;
                Pixels::from_fn(w, h, |_, _| shade)
            }
            '▔' => self.fill(|_, y| y < eighths(h, 1)),
            '▕' => self.fill(|x, _| x >= w - eighths(w, 1)),
            _ => {
                // Quadrants: bits for upper left, upper right, lower left,
                // lower right, from ▖ on.
                let quadrants = [
                    0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110,
                    0b0111_u8,
                ];
                let bits = *quadrants.get(ch as usize - 0x2596)?;
                let (mid_x, mid_y) = (eighths(w, 4), eighths(h, 4));
                self.fill(|x, y| {
                    let index = u32::from(x >= mid_x) + 2 * u32::from(y >= mid_y);
                    bits & (0b1000 >> index) != 0
                })
            }
        })
    }

    /// Two columns of four dots. btop draws its graphs with these.
    fn braille(&self, ch: char) -> Pixels {
        let bits = ch as u32 - 0x2800;
        let (step_x, step_y) = (self.width as f32 / 2.0, self.height as f32 / 4.0);
        let radius = (step_x.min(step_y) * 0.36).max(0.75);
        Pixels::from_fn(self.width, self.height, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let (col, row) = ((x / step_x) as u32, (y / step_y) as u32);
            // The lowest row was added later, so its bits come last.
            let bit = if row >= 3 { 6 + col } else { row + 3 * col };
            if bits >> bit & 1 == 0 {
                return 0.0;
            }
            let centre = ((col as f32 + 0.5) * step_x, (row as f32 + 0.5) * step_y);
            radius + 0.5 - (x - centre.0).hypot(y - centre.1)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const METRICS: Metrics =
        Metrics { cell_width: 8, cell_height: 16, baseline: 12, underline_top: 14, line_width: 1 };

    /// Whether the cell is covered at a pixel.
    fn covered(ch: char, x: u32, y: u32) -> bool {
        let pixels = draw(ch, &METRICS).unwrap_or_else(|| panic!("{ch} is drawn"));
        pixels.row(y)[x as usize * 4 + 3] > 127
    }

    /// Which edges of the cell a character touches: up, right, down, left.
    fn edges(ch: char) -> [bool; 4] {
        [
            (0..8).any(|x| covered(ch, x, 0)),
            (0..16).any(|y| covered(ch, 7, y)),
            (0..8).any(|x| covered(ch, x, 15)),
            (0..16).any(|y| covered(ch, 0, y)),
        ]
    }

    #[test]
    fn the_table_covers_the_whole_block() {
        assert_eq!(LINES.len(), 128 * 4);
    }

    #[test]
    fn lines_touch_the_right_edges() {
        let cases = [
            ('─', [false, true, false, true]),
            ('│', [true, false, true, false]),
            ('┌', [false, true, true, false]),
            ('┐', [false, false, true, true]),
            ('└', [true, true, false, false]),
            ('┘', [true, false, false, true]),
            ('├', [true, true, true, false]),
            ('┤', [true, false, true, true]),
            ('┬', [false, true, true, true]),
            ('┴', [true, true, false, true]),
            ('┼', [true; 4]),
            ('╋', [true; 4]),
            ('╭', [false, true, true, false]),
            ('╮', [false, false, true, true]),
            ('╯', [true, false, false, true]),
            ('╰', [true, true, false, false]),
            ('╴', [false, false, false, true]),
            ('╷', [false, false, true, false]),
            ('╿', [true, false, true, false]),
        ];
        for (ch, expected) in cases {
            assert_eq!(edges(ch), expected, "{ch}");
        }
    }

    #[test]
    fn heavy_lines_are_thicker() {
        let thickness = |ch| (0..16).filter(|y| covered(ch, 4, *y)).count();
        assert_eq!((thickness('─'), thickness('━')), (1, 2));
    }

    #[test]
    fn blocks_cover_their_share() {
        let count =
            |ch| (0..16).map(|y| (0..8).filter(|x| covered(ch, *x, y)).count()).sum::<usize>();
        for (ch, pixels) in [
            ('█', 128),
            ('▀', 64),
            ('▄', 64),
            ('▌', 64),
            ('▐', 64),
            ('▁', 16),
            ('▏', 16),
            ('▕', 16),
            ('▔', 16),
        ] {
            assert_eq!(count(ch), pixels, "{ch}");
        }
        assert!(covered('▖', 0, 15) && count('▖') == 32);
        assert!(covered('▝', 7, 0) && count('▝') == 32);
        assert!(!covered('▟', 0, 0) && count('▟') == 96);
        assert!(!covered('▙', 7, 0) && count('▙') == 96);
    }

    #[test]
    fn braille_dots_are_in_place() {
        assert_eq!(draw('\u{2800}', &METRICS).map(|p| p.data.iter().any(|b| *b > 0)), Some(false));
        assert!(covered('\u{2801}', 1, 1) && !covered('\u{2801}', 5, 1));
        assert!(covered('\u{2880}', 5, 13) && !covered('\u{2880}', 1, 13));
    }

    #[test]
    fn dashes_and_double_lines_are_left_to_the_font() {
        for ch in ['┄', '═', '╬', '╱', 'a'] {
            assert_eq!(draw(ch, &METRICS), None, "{ch}");
        }
    }
}

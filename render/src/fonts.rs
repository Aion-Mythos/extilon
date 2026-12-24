// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns characters into pictures of them.
//!
//! fontconfig picks the font file, HarfBuzz picks the glyphs and places them,
//! and FreeType draws them.

use std::collections::HashMap;
use std::ffi::{c_char, c_int};

use freetype::bitmap::PixelMode;
use freetype::face::LoadFlag;
use freetype::{Face, Library};
use harfbuzz_sys::freetype::hb_ft_font_create_referenced;
use harfbuzz_sys::{
    hb_buffer_add_utf8, hb_buffer_create, hb_buffer_destroy, hb_buffer_get_glyph_infos,
    hb_buffer_get_glyph_positions, hb_buffer_guess_segment_properties, hb_font_destroy, hb_shape,
};

use crate::fontconfig::{self, FontFile, Query};
use crate::pixels::Pixels;

/// Used when even the generic monospace family cannot be found by name.
const LAST_RESORT: &str = "monospace";

/// Bold and italic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub(crate) struct Style {
    pub(crate) bold: bool,
    pub(crate) italic: bool,
}

/// Sizes that follow from the font, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Metrics {
    /// Width of one cell.
    pub cell_width: u32,
    /// Height of one cell.
    pub cell_height: u32,
    /// Distance from the top of the cell to the line that letters stand on.
    pub baseline: i32,
    /// Distance from the top of the cell to the top of the underline.
    pub underline_top: i32,
    /// Thickness of underlines and box-drawing lines.
    pub line_width: u32,
}

/// A glyph picture and where it goes in the cell.
pub(crate) struct Glyph {
    pub(crate) pixels: Pixels,
    /// Offset of the left edge from the left edge of the cell.
    pub(crate) left: i32,
    /// Offset of the top edge from the top edge of the cell.
    pub(crate) top: i32,
}

/// One glyph chosen by HarfBuzz. Offsets are in 1/64 pixel.
struct Shaped {
    glyph: u32,
    x: i32,
    y: i32,
}

/// The fonts in use at one size.
pub(crate) struct Fonts {
    library: Library,
    family: String,
    size_px: u32,
    metrics: Metrics,
    faces: Vec<Face>,
    /// Which face a file was loaded as. `None` marks a file that is broken.
    loaded: HashMap<FontFile, Option<usize>>,
    /// The main face of each style.
    main: HashMap<Style, Option<usize>>,
    /// The face found for characters that the main one lacks.
    fallback: HashMap<(char, Style), Option<usize>>,
}

impl Fonts {
    /// Loads `family` with an em size of `size_px`. Returns `None` only if the
    /// system has no usable font at all.
    pub(crate) fn load(family: &str, size_px: u32) -> Option<Self> {
        let family = fontconfig::resolve_family(family).unwrap_or_else(|| LAST_RESORT.to_owned());
        let mut fonts = Self {
            library: Library::init().ok()?,
            family,
            size_px: size_px.max(4),
            metrics: Metrics::default(),
            faces: Vec::new(),
            loaded: HashMap::new(),
            main: HashMap::new(),
            fallback: HashMap::new(),
        };
        let regular = fonts.main_face(Style::default())?;
        fonts.metrics = measure(&fonts.faces[regular])?;
        Some(fonts)
    }

    pub(crate) fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// Name of the family that was really loaded.
    pub(crate) fn family(&self) -> &str {
        &self.family
    }

    /// Draws one cell's text: a character plus its combining marks. `cells` is
    /// the number of cells it may cover. Returns `None` if nothing is visible.
    pub(crate) fn draw(&mut self, text: &str, style: Style, cells: u32) -> Option<Glyph> {
        let first = text.chars().next()?;
        let index = self.face_for(first, style)?;
        let mut picture: Option<Glyph> = None;
        // Nearly every cell is one character, which needs no shaping.
        let glyphs = if text.len() == first.len_utf8() {
            let glyph = self.faces[index].get_char_index(first as usize).unwrap_or(0);
            vec![Shaped { glyph, x: 0, y: 0 }]
        } else {
            shape(&self.faces[index], text)
        };
        for shaped in glyphs {
            let Some(part) = self.draw_glyph(index, &shaped, cells) else { continue };
            picture = Some(match picture {
                None => part,
                Some(base) => overlay(base, &part),
            });
        }
        picture
    }

    fn draw_glyph(&self, index: usize, shaped: &Shaped, cells: u32) -> Option<Glyph> {
        let face = &self.faces[index];
        // Light hinting only moves things vertically, so widths stay true.
        let flags = LoadFlag::RENDER | LoadFlag::TARGET_LIGHT | LoadFlag::COLOR;
        face.load_glyph(shaped.glyph, flags).ok()?;
        let slot = face.glyph();
        let bitmap = slot.bitmap();
        let (width, height) = (bitmap.width() as u32, bitmap.rows() as u32);
        if width == 0 || height == 0 {
            return None;
        }
        let rows = bitmap.buffer().chunks(bitmap.pitch().unsigned_abs() as usize);
        let pixels = match bitmap.pixel_mode().ok()? {
            PixelMode::Gray => Pixels::from_mask(width, height, rows),
            PixelMode::Mono => Pixels::from_bits(width, height, rows),
            PixelMode::Bgra => {
                return self.fit_picture(Pixels::from_bgra(width, height, rows), cells);
            }
            _ => return None,
        };
        Some(Glyph {
            pixels,
            left: slot.bitmap_left() + (shaped.x >> 6),
            top: self.metrics.baseline - slot.bitmap_top() - (shaped.y >> 6),
        })
    }

    /// Emoji come as pictures of one fixed size. Scales one to fit its cells.
    fn fit_picture(&self, pixels: Pixels, cells: u32) -> Option<Glyph> {
        let (box_w, box_h) = (self.metrics.cell_width * cells, self.metrics.cell_height);
        let scaled = pixels.fit(box_w, box_h)?;
        let left = (box_w - scaled.width) as i32 / 2;
        let top = (box_h - scaled.height) as i32 / 2;
        Some(Glyph { pixels: scaled, left, top })
    }

    // --- Choosing a face ------------------------------------------------------

    fn face_for(&mut self, ch: char, style: Style) -> Option<usize> {
        let main = self.main_face(style).or_else(|| self.main_face(Style::default()))?;
        // Emoji should be in colour, even if the text font has a plain one.
        if !is_emoji(ch) && self.has(main, ch) {
            return Some(main);
        }
        if let Some(known) = self.fallback.get(&(ch, style)) {
            return known.or(Some(main));
        }
        let family = if is_emoji(ch) { "emoji" } else { self.family.as_str() };
        let query = Query { family, bold: style.bold, italic: style.italic };
        let found = fontconfig::find_containing(query, ch)
            .and_then(|file| self.load_file(file))
            .filter(|index| self.has(*index, ch));
        self.fallback.insert((ch, style), found);
        found.or(Some(main))
    }

    fn has(&self, face: usize, ch: char) -> bool {
        self.faces[face].get_char_index(ch as usize).is_some_and(|glyph| glyph != 0)
    }

    fn main_face(&mut self, style: Style) -> Option<usize> {
        if let Some(known) = self.main.get(&style) {
            return *known;
        }
        let query = Query { family: &self.family, bold: style.bold, italic: style.italic };
        let face = fontconfig::find(query).and_then(|file| self.load_file(file));
        self.main.insert(style, face);
        face
    }

    fn load_file(&mut self, file: FontFile) -> Option<usize> {
        if let Some(known) = self.loaded.get(&file) {
            return *known;
        }
        let face = self.library.new_face(&file.path, file.index).ok();
        let index = face.filter(|face| set_size(face, self.size_px)).map(|face| {
            self.faces.push(face);
            self.faces.len() - 1
        });
        self.loaded.insert(file, index);
        index
    }
}

/// Sets the size. Fonts made of pictures only have a few, so the smallest one
/// that is large enough is chosen, to be scaled down later.
fn set_size(face: &Face, size_px: u32) -> bool {
    if face.is_scalable() {
        return face.set_pixel_sizes(0, size_px).is_ok();
    }
    let raw = face.raw();
    let heights = (0..raw.num_fixed_sizes).map(|i| {
        // SAFETY: FreeType guarantees `num_fixed_sizes` entries in this array.
        (i, unsafe { (*raw.available_sizes.offset(i as isize)).height } as u32)
    });
    let best = heights.min_by_key(|(_, height)| (*height < size_px, height.abs_diff(size_px)));
    best.is_some_and(|(strike, _)| face.select_size(strike).is_ok())
}

fn measure(face: &Face) -> Option<Metrics> {
    let size = face.size_metrics()?;
    let round = |fixed: i64| ((fixed + 32) >> 6) as i32;
    face.load_char('M' as usize, LoadFlag::DEFAULT | LoadFlag::NO_HINTING).ok()?;
    let cell_width = round(face.glyph().advance().x).max(1) as u32;
    let baseline = round(size.ascender);
    let cell_height = (baseline - round(size.descender)).max(1) as u32;

    let scale = |units: i16| (i64::from(units) * size.y_scale) >> 16;
    let line_width = round(scale(face.underline_thickness())).max(1) as u32;
    // The font gives the middle of the line, as a distance above the baseline.
    let middle = round(scale(face.underline_position()));
    let lowest = cell_height as i32 - line_width as i32;
    let underline_top = (baseline - middle - line_width as i32 / 2).min(lowest);
    Some(Metrics { cell_width, cell_height, baseline, underline_top, line_width })
}

/// Lets HarfBuzz choose and place the glyphs of a character with marks.
fn shape(face: &Face, text: &str) -> Vec<Shaped> {
    let Ok(len) = c_int::try_from(text.len()) else { return Vec::new() };
    // SAFETY: the font and the buffer are created here and destroyed below.
    // HarfBuzz returns arrays of `count` entries that live as long as the
    // buffer, and they are copied before it is destroyed.
    unsafe {
        let font = hb_ft_font_create_referenced(std::ptr::from_ref(face.raw()).cast_mut());
        let buffer = hb_buffer_create();
        hb_buffer_add_utf8(buffer, text.as_ptr().cast::<c_char>(), len, 0, len);
        hb_buffer_guess_segment_properties(buffer);
        hb_shape(font, buffer, std::ptr::null(), 0);

        let mut count = 0;
        let infos = hb_buffer_get_glyph_infos(buffer, &raw mut count);
        let positions = hb_buffer_get_glyph_positions(buffer, &raw mut count);
        let mut pen = (0, 0);
        let mut glyphs = Vec::with_capacity(count as usize);
        for i in 0..count as usize {
            let (info, at) = (&*infos.add(i), &*positions.add(i));
            glyphs.push(Shaped {
                glyph: info.codepoint,
                x: pen.0 + at.x_offset,
                y: pen.1 + at.y_offset,
            });
            pen = (pen.0 + at.x_advance, pen.1 + at.y_advance);
        }
        hb_buffer_destroy(buffer);
        hb_font_destroy(font);
        glyphs
    }
}

/// Draws `top` over `base`, in a picture large enough for both.
fn overlay(base: Glyph, top: &Glyph) -> Glyph {
    let left = base.left.min(top.left);
    let upper = base.top.min(top.top);
    let right = |g: &Glyph| g.left + g.pixels.width as i32;
    let lower = |g: &Glyph| g.top + g.pixels.height as i32;
    let width = right(&base).max(right(top)) - left;
    let height = lower(&base).max(lower(top)) - upper;
    let mut pixels = Pixels::new(width as u32, height as u32, base.pixels.colored);
    for glyph in [&base, top] {
        pixels.blend(&glyph.pixels, (glyph.left - left) as u32, (glyph.top - upper) as u32);
    }
    Glyph { pixels, left, top: upper }
}

/// Characters that are pictures unless a program asks otherwise.
fn is_emoji(ch: char) -> bool {
    matches!(ch, '\u{1f300}'..='\u{1f64f}' | '\u{1f680}'..='\u{1f6ff}' | '\u{1f900}'..='\u{1faff}'
        | '\u{231a}'..='\u{231b}' | '\u{23e9}'..='\u{23f3}' | '\u{2705}' | '\u{274c}' | '\u{274e}'
        | '\u{2728}' | '\u{2753}'..='\u{2757}' | '\u{26a1}' | '\u{2b50}' | '\u{1f1e6}'..='\u{1f1ff}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fonts() -> Fonts {
        Fonts::load("monospace", 16).expect("a monospace font is installed")
    }

    #[test]
    fn cells_have_a_sensible_size() {
        let m = fonts().metrics();
        assert!((7..=12).contains(&m.cell_width), "{m:?}");
        assert!((16..=26).contains(&m.cell_height), "{m:?}");
        assert!(m.baseline > 0 && m.baseline < m.cell_height as i32, "{m:?}");
        assert!(m.underline_top + m.line_width as i32 <= m.cell_height as i32, "{m:?}");
    }

    #[test]
    fn letters_are_visible_and_spaces_are_not() {
        let mut fonts = fonts();
        let glyph = fonts.draw("M", Style::default(), 1).expect("M");
        assert!(!glyph.pixels.colored);
        assert!(glyph.pixels.width <= fonts.metrics().cell_width + 1);
        assert!(fonts.draw(" ", Style::default(), 1).is_none());
    }

    #[test]
    fn marks_make_a_character_taller() {
        let mut fonts = fonts();
        let plain = fonts.draw("x", Style::default(), 1).expect("x").pixels.height;
        let marked = fonts.draw("x\u{301}", Style::default(), 1).expect("x with acute");
        assert!(marked.pixels.height > plain);
    }

    #[test]
    fn an_unknown_family_falls_back() {
        let fonts = Fonts::load("No Such Font 123", 16).expect("fallback");
        assert_eq!(fonts.family(), LAST_RESORT);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns a terminal into a list of rectangles.
//!
//! Every frame is built from scratch: first all backgrounds, then the cursor,
//! then text and lines. That is simple, always correct, and takes well under a
//! millisecond, so there is no bookkeeping about which cells changed. Frames
//! are only built when something did change.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use extilon_core::cell::{Action, Cell, Flags, ImageTile, Underline};
use extilon_core::color::{Color, Palette, Rgb};
use extilon_core::grid::{LineId, Row};
use extilon_core::image::{Picture as Image, PictureTile};
use extilon_core::selection::Point;
use extilon_core::terminal::{CursorShape, Terminal};

use crate::atlas::{Atlas, Change, Slot};
use crate::boxdraw;
use crate::bridge::{CursorArea, Frame, Vertex, load_image};
use crate::fonts::{Fonts, Glyph, Metrics, Style};
use crate::pixels::Pixels;

/// A terminal that the shell's reader thread and the window share.
pub type SharedTerminal = Arc<Mutex<Terminal>>;

/// Everything about the look that is not part of the terminal itself.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct View {
    /// Space around the grid, in logical pixels.
    pub padding: f32,
    /// Whether the window has the keyboard. Without it the cursor is hollow.
    pub focused: bool,
    /// Whether a blinking cursor is in its visible phase.
    pub cursor_on: bool,
    /// Whether blinking text is in its hidden phase.
    pub blink_off: bool,
    /// The address of the link under the mouse, which is underlined.
    pub hovered_link: Option<String>,
    /// Text that an input method is still composing.
    pub preedit: String,
}

/// The picture that the fetch shows, and the number of cells it covers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logo {
    /// Path of a PNG or SVG file, or a Qt resource.
    pub path: String,
    /// Width in cells.
    pub cols: u16,
    /// Height in cells.
    pub rows: u16,
}

/// A picture in the atlas, and where it goes relative to its cell.
#[derive(Debug, Clone, Copy)]
struct Sprite {
    slot: Slot,
    left: i32,
    top: i32,
}

/// What a sprite in the cache shows.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Picture {
    /// One character, and whether it is two cells wide.
    Char(char, Style, bool),
    /// A character with combining marks.
    Cluster(String, Style, bool),
    Underline(u8),
    Tile(ImageTile),
    /// A cell of a picture from a program. Fonts change the cell size, and
    /// then the cache is cleared, so the size need not be part of this.
    Program(PictureTile),
}

/// Draws one terminal.
#[derive(Default)]
pub struct Painter {
    terminal: Option<SharedTerminal>,
    fonts: Option<Fonts>,
    font: (String, u32),
    metrics: Metrics,
    view: View,
    logo: Option<Logo>,
    logo_pixels: Option<Pixels>,
    canvas: Canvas,
}

impl Painter {
    /// Sets the terminal to draw.
    pub fn set_terminal(&mut self, terminal: SharedTerminal) {
        self.terminal = Some(terminal);
    }

    /// Loads a font. `size_px` is its size in physical pixels. Returns the size
    /// of a cell.
    pub fn set_font(&mut self, family: &str, size_px: u32) -> Metrics {
        if self.fonts.is_none() || (self.font.0.as_str(), self.font.1) != (family, size_px) {
            self.font = (family.to_owned(), size_px);
            self.fonts = Fonts::load(family, size_px);
            self.metrics = self.fonts.as_ref().map(Fonts::metrics).unwrap_or_default();
            self.canvas.forget_pictures();
            self.logo_pixels = None;
        }
        self.metrics
    }

    /// Sizes of the current font, all zero before one is set.
    pub fn metrics(&self) -> Metrics {
        self.metrics
    }

    /// Name of the font that was really loaded, which differs from the wanted
    /// one if that is not installed.
    pub fn font_family(&self) -> &str {
        self.fonts.as_ref().map_or("", Fonts::family)
    }

    /// Changes focus, cursor phase and so on.
    pub fn set_view(&mut self, view: View) {
        self.view = view;
    }

    /// The current view.
    pub fn view(&self) -> &View {
        &self.view
    }

    /// Sets the picture that image cells show.
    pub fn set_logo(&mut self, logo: Logo) {
        if self.logo.as_ref() != Some(&logo) {
            self.logo = Some(logo);
            self.logo_pixels = None;
            self.canvas.forget_pictures();
        }
    }

    // --- Called from C++ ------------------------------------------------------

    pub(crate) fn vertices(&self) -> &[Vertex] {
        &self.canvas.vertices
    }

    pub(crate) fn atlas_bytes(&self) -> &[u8] {
        self.canvas.atlas.bytes()
    }

    pub(crate) fn cursor_area(&self) -> CursorArea {
        let at = self
            .terminal
            .as_ref()
            .map(|t| t.lock().unwrap_or_else(PoisonError::into_inner).cursor());
        let at = at.unwrap_or_default();
        let scale = self.canvas.scale;
        let (width, height) =
            (self.metrics.cell_width as f32 / scale, self.metrics.cell_height as f32 / scale);
        CursorArea {
            x: self.view.padding + at.col as f32 * width,
            y: self.view.padding + at.row as f32 * height,
            width,
            height,
        }
    }

    /// Builds the vertex list. Sizes and the origin are in physical pixels.
    ///
    /// This runs on Qt's render thread while the GUI thread waits, so nothing
    /// else touches the painter meanwhile.
    pub(crate) fn paint(
        &mut self,
        width: f32,
        height: f32,
        scale: f32,
        origin_x: f32,
        origin_y: f32,
        force: bool,
    ) -> Frame {
        let changed = self.build(width, height, scale, (origin_x, origin_y), force);
        let atlas_size = self.canvas.atlas.size();
        let (atlas_changed, (dirty_x, dirty_y, dirty_width, dirty_height)) =
            match self.canvas.atlas.take_changed() {
                Change::None => (false, (0, 0, 0, 0)),
                Change::Part(x, y, width, height) => (false, (x, y, width, height)),
                Change::Whole => (true, (0, 0, 0, 0)),
            };
        Frame { changed, atlas_changed, atlas_size, dirty_x, dirty_y, dirty_width, dirty_height }
    }

    fn build(
        &mut self,
        width: f32,
        height: f32,
        scale: f32,
        origin: (f32, f32),
        force: bool,
    ) -> bool {
        let Some(shared) = self.terminal.clone() else { return false };
        // A panic on the reader thread leaves the grid usable, so go on.
        let terminal = shared.lock().unwrap_or_else(PoisonError::into_inner);
        if terminal.is_synchronizing() && !force && !self.canvas.vertices.is_empty() {
            return false;
        }
        let Some(fonts) = &mut self.fonts else { return false };
        // Glyphs are only sharp if they start on a whole physical pixel, and
        // with fractional scaling the item itself might not.
        let snap = |v: f32| v.round() - v;
        self.canvas.begin((snap(origin.0), snap(origin.1)), scale);
        let mut frame = FrameBuilder {
            terminal: &terminal,
            palette: terminal.palette(),
            fonts,
            metrics: self.metrics,
            view: &self.view,
            logo: self.logo.as_ref(),
            logo_pixels: &mut self.logo_pixels,
            canvas: &mut self.canvas,
            padding: (self.view.padding * scale).round() as i32,
            top: terminal.view_top(),
        };
        frame.draw(width, height);
        if self.canvas.overflowed {
            // Thousands of glyphs from old frames fill the atlas. Start it
            // over with only what this frame needs.
            self.canvas.forget_pictures();
            drop(terminal);
            return self.build(width, height, scale, origin, force);
        }
        true
    }
}

/// The growing vertex list, with the atlas it refers to.
struct Canvas {
    atlas: Atlas,
    sprites: HashMap<Picture, Option<Sprite>>,
    vertices: Vec<Vertex>,
    offset: (f32, f32),
    scale: f32,
    /// Set when a picture did not fit into the atlas.
    overflowed: bool,
    /// Set after the atlas was just emptied, to not do that twice in a row.
    fresh: bool,
}

impl Default for Canvas {
    fn default() -> Self {
        Self {
            atlas: Atlas::new(),
            sprites: HashMap::new(),
            vertices: Vec::new(),
            offset: (0.0, 0.0),
            scale: 1.0,
            overflowed: false,
            fresh: true,
        }
    }
}

impl Canvas {
    fn begin(&mut self, offset: (f32, f32), scale: f32) {
        self.vertices.clear();
        (self.offset, self.scale) = (offset, scale);
        self.overflowed = false;
    }

    fn forget_pictures(&mut self) {
        self.sprites.clear();
        self.atlas = Atlas::new();
        self.overflowed = false;
        self.fresh = true;
    }

    /// Looks a picture up, or makes it with `draw` and stores it.
    fn sprite(&mut self, picture: Picture, draw: impl FnOnce() -> Option<Glyph>) -> Option<Sprite> {
        if let Some(known) = self.sprites.get(&picture) {
            return *known;
        }
        let sprite = draw().and_then(|glyph| {
            let slot = self.atlas.insert(&glyph.pixels);
            self.overflowed |= slot.is_none() && !self.fresh;
            Some(Sprite { slot: slot?, left: glyph.left, top: glyph.top })
        });
        self.sprites.insert(picture, sprite);
        sprite
    }

    /// Adds a rectangle in physical pixels. `from` and `to` are corners in the
    /// atlas, also in pixels.
    fn quad(
        &mut self,
        area: [f32; 4],
        from: (f32, f32),
        to: (f32, f32),
        color: [u8; 4],
        colored: bool,
    ) {
        let [x, y, width, height] = area;
        let size = self.atlas.size() as f32;
        for (right, down) in [(false, false), (true, false), (false, true), (true, true)] {
            let px = if right { x + width } else { x } + self.offset.0;
            let py = if down { y + height } else { y } + self.offset.1;
            self.vertices.push(Vertex {
                x: px / self.scale,
                y: py / self.scale,
                u: if right { to.0 } else { from.0 } / size,
                v: if down { to.1 } else { from.1 } / size,
                color,
                colored: f32::from(u8::from(colored)),
            });
        }
    }

    /// Adds a rectangle in one colour.
    fn fill(&mut self, x: i32, y: i32, width: i32, height: i32, color: Rgb) {
        let area = [x, y, width, height].map(|v| v as f32);
        self.quad(area, Atlas::WHITE, Atlas::WHITE, [color.r, color.g, color.b, 255], false);
    }

    /// Adds a sprite for the cell whose top left corner is at `x`, `y`.
    fn stamp(&mut self, sprite: Sprite, x: i32, y: i32, color: Rgb) {
        let Slot { x: u, y: v, width, height, colored } = sprite.slot;
        let area = [x + sprite.left, y + sprite.top, width as i32, height as i32].map(|n| n as f32);
        let corner = |x: u32, y: u32| (x as f32, y as f32);
        let color = [color.r, color.g, color.b, 255];
        self.quad(area, corner(u, v), corner(u + width, v + height), color, colored);
    }
}

/// Everything needed while one frame is built.
struct FrameBuilder<'a> {
    terminal: &'a Terminal,
    palette: &'a Palette,
    fonts: &'a mut Fonts,
    metrics: Metrics,
    view: &'a View,
    logo: Option<&'a Logo>,
    logo_pixels: &'a mut Option<Pixels>,
    canvas: &'a mut Canvas,
    padding: i32,
    /// First row in view.
    top: LineId,
}

impl FrameBuilder<'_> {
    fn draw(&mut self, width: f32, height: f32) {
        self.canvas.fresh = self.canvas.sprites.is_empty();
        let background = self.background(Color::Default);
        self.canvas.fill(0, 0, width.ceil() as i32, height.ceil() as i32, background);

        let terminal = self.terminal;
        let rows: Vec<(usize, &Row)> = (0..terminal.rows())
            .filter_map(|row| Some((row, terminal.grid().line(self.top + row as LineId)?)))
            .collect();
        for (index, row) in &rows {
            self.row_background(*index, row);
        }
        let covered = self.cursor();
        for (index, row) in &rows {
            for (col, cell) in row.cells.iter().enumerate() {
                let under_cursor = covered == Some((*index, col));
                self.cell(*index, col, cell, under_cursor);
            }
        }
        self.preedit();
    }

    fn x(&self, col: usize) -> i32 {
        self.padding + col as i32 * self.metrics.cell_width as i32
    }

    fn y(&self, row: usize) -> i32 {
        self.padding + row as i32 * self.metrics.cell_height as i32
    }

    // --- Colours --------------------------------------------------------------

    fn background(&self, color: Color) -> Rgb {
        match color {
            Color::Default if self.terminal.modes().reverse_video => self.palette.foreground,
            _ => self.palette.fill(color),
        }
    }

    fn foreground(&self, color: Color) -> Rgb {
        match color {
            Color::Default if self.terminal.modes().reverse_video => self.palette.background,
            _ => self.palette.text(color),
        }
    }

    /// Final text and background colours of a cell.
    fn colors(&self, cell: &Cell) -> (Rgb, Rgb) {
        let (mut text, mut fill) = (self.foreground(cell.fg), self.background(cell.bg));
        if cell.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut text, &mut fill);
        }
        if cell.flags.contains(Flags::DIM) {
            text = text.mix(fill, 0.4);
        }
        (text, fill)
    }

    // --- Layers ---------------------------------------------------------------

    /// Fills cells that do not have the default background, joining runs.
    fn row_background(&mut self, index: usize, row: &Row) {
        let default = self.background(Color::Default);
        let line = self.top + index as LineId;
        let selection = self.terminal.selection();
        let mut run: Option<(usize, Rgb)> = None;
        // One extra step past the end closes the last run.
        for col in 0..=self.terminal.cols() {
            let fill = if col == self.terminal.cols() {
                None
            } else if selection.is_some_and(|s| s.contains(Point { line, col })) {
                Some(self.palette.selection)
            } else {
                Some(self.colors(row.cell(col)).1).filter(|fill| *fill != default)
            };
            if let Some((start, color)) = run.filter(|(_, color)| fill != Some(*color)) {
                let (x, y) = (self.x(start), self.y(index));
                self.canvas.fill(x, y, self.x(col) - x, self.metrics.cell_height as i32, color);
                run = None;
            }
            run = run.or(fill.map(|fill| (col, fill)));
        }
    }

    /// Draws the cursor. Returns the cell it covers, whose text then needs
    /// another colour to stay readable.
    fn cursor(&mut self) -> Option<(usize, usize)> {
        let style = self.terminal.cursor_style();
        let at = self.terminal.cursor();
        let row = at.row + self.terminal.view_offset();
        let blinked_off = style.blink && self.view.focused && !self.view.cursor_on;
        if !self.terminal.modes().cursor_visible || row >= self.terminal.rows() || blinked_off {
            return None;
        }
        let wide = self.terminal.grid().row(at.row).cell(at.col).flags.contains(Flags::WIDE);
        let width = self.metrics.cell_width as i32 * if wide { 2 } else { 1 };
        let height = self.metrics.cell_height as i32;
        let (x, y, color) = (self.x(at.col), self.y(row), self.palette.cursor);
        let line = self.metrics.line_width as i32;
        if !self.view.focused {
            self.canvas.fill(x, y, width, line, color);
            self.canvas.fill(x, y + height - line, width, line, color);
            self.canvas.fill(x, y, line, height, color);
            self.canvas.fill(x + width - line, y, line, height, color);
            return None;
        }
        match style.shape {
            CursorShape::Block => {
                self.canvas.fill(x, y, width, height, color);
                return Some((row, at.col));
            }
            CursorShape::Bar => self.canvas.fill(x, y, line * 2, height, color),
            CursorShape::Underline => {
                self.canvas.fill(x, y + height - line * 2, width, line * 2, color);
            }
        }
        None
    }

    fn cell(&mut self, row: usize, col: usize, cell: &Cell, under_cursor: bool) {
        // Most of the screen is empty, so leave early.
        if cell.ch == ' ' && cell.extra.is_none() && cell.flags == Flags::default() {
            return;
        }
        let (x, y) = (self.x(col), self.y(row));
        let (mut text, _) = self.colors(cell);
        if under_cursor {
            text = self.background(Color::Default);
        }
        if let Some(tile) = cell.extra.as_ref().and_then(|extra| extra.image)
            && self.tile(x, y, tile)
        {
            return;
        }
        if let Some(tile) = cell.extra.as_ref().and_then(|extra| extra.picture) {
            self.picture(x, y, tile);
            return;
        }
        if cell.flags.contains(Flags::BLINK) && self.view.blink_off {
            return;
        }
        let spacer = cell.flags.contains(Flags::WIDE_SPACER);
        if !spacer && !cell.flags.contains(Flags::HIDDEN) {
            self.glyph(x, y, cell, text);
        }
        self.lines(x, y, cell, text);
        if self.is_hovered(cell) && cell.flags.underline() == Underline::None {
            let Metrics { cell_width, underline_top, line_width, .. } = self.metrics;
            self.canvas.fill(x, y + underline_top, cell_width as i32, line_width as i32, text);
        }
    }

    fn is_hovered(&self, cell: &Cell) -> bool {
        let Some(hovered) = &self.view.hovered_link else { return false };
        let action = cell.extra.as_ref().and_then(|extra| extra.action.as_deref());
        matches!(action, Some(Action::Link(address)) if address == hovered)
    }

    fn glyph(&mut self, x: i32, y: i32, cell: &Cell, color: Rgb) {
        let combining = cell.extra.as_ref().map_or("", |extra| extra.combining.as_str());
        if cell.ch == ' ' && combining.is_empty() {
            return;
        }
        let style = Style {
            bold: cell.flags.contains(Flags::BOLD),
            italic: cell.flags.contains(Flags::ITALIC),
        };
        let wide = cell.flags.contains(Flags::WIDE);
        let cells = if wide { 2 } else { 1 };
        let (fonts, metrics) = (&mut *self.fonts, &self.metrics);
        let sprite = if combining.is_empty() {
            self.canvas.sprite(Picture::Char(cell.ch, style, wide), || {
                let drawn = boxdraw::draw(cell.ch, metrics);
                drawn
                    .map(|pixels| Glyph { pixels, left: 0, top: 0 })
                    .or_else(|| fonts.draw(cell.ch.encode_utf8(&mut [0; 4]), style, cells))
            })
        } else {
            let text = format!("{}{combining}", cell.ch);
            let draw = || fonts.draw(&text, style, cells);
            self.canvas.sprite(Picture::Cluster(text.clone(), style, wide), draw)
        };
        if let Some(sprite) = sprite {
            self.canvas.stamp(sprite, x, y, color);
        }
    }

    /// Underline, strikethrough and overline.
    fn lines(&mut self, x: i32, y: i32, cell: &Cell, text: Rgb) {
        let Metrics { cell_width, baseline, underline_top, line_width, .. } = self.metrics;
        let (width, thick) = (cell_width as i32, line_width as i32);
        let own_color = cell.extra.as_ref().map_or(Color::Default, |extra| extra.underline_color);
        let color = if own_color == Color::Default { text } else { self.palette.text(own_color) };
        match cell.flags.underline() {
            Underline::None => {}
            Underline::Single => self.canvas.fill(x, y + underline_top, width, thick, color),
            Underline::Double => {
                let upper = underline_top - 2 * thick;
                self.canvas.fill(x, y + upper, width, thick, color);
                self.canvas.fill(x, y + underline_top, width, thick, color);
            }
            fancy => {
                let metrics = self.metrics;
                let draw = || Some(fancy_underline(fancy, &metrics));
                if let Some(sprite) = self.canvas.sprite(Picture::Underline(fancy as u8), draw) {
                    self.canvas.stamp(sprite, x, y, color);
                }
            }
        }
        if cell.flags.contains(Flags::STRIKE) {
            // About the middle of a lowercase letter.
            self.canvas.fill(x, y + baseline * 7 / 10, width, thick, text);
        }
        if cell.flags.contains(Flags::OVERLINE) {
            self.canvas.fill(x, y, width, thick, text);
        }
    }

    /// One cell of the logo. Returns false if there is no picture, and the
    /// cell's text has to do.
    fn tile(&mut self, x: i32, y: i32, tile: ImageTile) -> bool {
        let Some(logo) = self.logo else { return false };
        let (cell_w, cell_h) = (self.metrics.cell_width, self.metrics.cell_height);
        let (width, height) = (cell_w * u32::from(logo.cols), cell_h * u32::from(logo.rows));
        // An unreadable file gives no data. That is kept as well, so that it is
        // not tried again for every tile.
        let whole = self.logo_pixels.get_or_insert_with(|| {
            let mut whole = Pixels::new(width, height, true);
            if !load_image(&logo.path, width, height, &mut whole.data) {
                whole.data.clear();
            }
            whole
        });
        if whole.data.is_empty() {
            return false;
        }
        let (left, top) = (cell_w * u32::from(tile.col), cell_h * u32::from(tile.row));
        let draw =
            || Some(Glyph { pixels: whole.crop(left, top, cell_w, cell_h), left: 0, top: 0 });
        if let Some(sprite) = self.canvas.sprite(Picture::Tile(tile), draw) {
            self.canvas.stamp(sprite, x, y, Rgb::default());
        }
        true
    }

    /// One cell of a picture from a program. A picture that is no longer kept
    /// leaves the cell empty.
    fn picture(&mut self, x: i32, y: i32, tile: PictureTile) {
        let terminal = self.terminal;
        let Some(image) = terminal.images().get(tile.key) else { return };
        let (width, height) = (self.metrics.cell_width, self.metrics.cell_height);
        let draw =
            || Some(Glyph { pixels: scale(image, tile.source, width, height), left: 0, top: 0 });
        if let Some(sprite) = self.canvas.sprite(Picture::Program(tile), draw) {
            self.canvas.stamp(sprite, x, y, Rgb::default());
        }
    }

    /// Text that an input method is composing goes at the cursor, underlined.
    fn preedit(&mut self) {
        let at = self.terminal.cursor();
        let (mut x, y) = (self.x(at.col), self.y(at.row));
        for ch in self.view.preedit.chars() {
            let (text, fill) = (self.palette.foreground, self.palette.background);
            let mut cell = Cell { ch, ..Cell::default() };
            cell.flags.set_underline(Underline::Single);
            self.canvas.fill(
                x,
                y,
                self.metrics.cell_width as i32,
                self.metrics.cell_height as i32,
                fill,
            );
            self.glyph(x, y, &cell, text);
            self.lines(x, y, &cell, text);
            x += self.metrics.cell_width as i32;
        }
    }
}

/// Scales a rectangle of a picture to one cell. Each pixel of the cell is
/// the average of the pixels of the picture that it covers, which keeps
/// shrunk photos smooth; when it covers less than one, it takes the nearest.
fn scale(image: &Image, [left, top, width, height]: [u32; 4], to_w: u32, to_h: u32) -> Pixels {
    let mut out = Pixels::new(to_w, to_h, true);
    let span = |start: u32, size: u32, to: u32, at: u32| {
        let from = u64::from(start) + u64::from(size) * u64::from(at) / u64::from(to);
        let end = u64::from(start) + (u64::from(size) * u64::from(at + 1)).div_ceil(u64::from(to));
        (from as u32, (end as u32).max(from as u32 + 1))
    };
    for dy in 0..to_h {
        let (y0, y1) = span(top, height, to_h, dy);
        for dx in 0..to_w {
            let (x0, x1) = span(left, width, to_w, dx);
            let mut sum = [0_u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let [r, g, b, a] = image.pixel(sx, sy).map(u32::from);
                    // Premultiplied, as the atlas wants, before averaging, so
                    // that transparent pixels do not darken their neighbours.
                    sum[0] += r * a / 255;
                    sum[1] += g * a / 255;
                    sum[2] += b * a / 255;
                    sum[3] += a;
                }
            }
            let count = (y1 - y0) * (x1 - x0);
            let at = ((dy * to_w + dx) * 4) as usize;
            for (slot, total) in out.data[at..at + 4].iter_mut().zip(sum) {
                *slot = (total / count) as u8;
            }
        }
    }
    out
}

/// Curly, dotted and dashed underlines, one cell wide so that they join up.
fn fancy_underline(kind: Underline, metrics: &Metrics) -> Glyph {
    let (width, thick) = (metrics.cell_width, metrics.line_width);
    let height = if kind == Underline::Curly { thick * 4 } else { thick };
    let pixels = Pixels::from_fn(width, height, |x, y| match kind {
        Underline::Curly => {
            let phase = (x as f32 + 0.5) / width as f32 * std::f32::consts::TAU;
            let half = thick as f32 / 2.0;
            let middle = height as f32 / 2.0 + phase.sin() * (height as f32 / 2.0 - half);
            half + 0.5 - (y as f32 + 0.5 - middle).abs()
        }
        Underline::Dotted => f32::from(u8::from(x / thick % 2 == 0)),
        _ => f32::from(u8::from(x * 4 / width % 4 != 3)),
    });
    let lowest = metrics.cell_height as i32 - height as i32;
    Glyph {
        pixels,
        left: 0,
        top: (metrics.underline_top - (height - thick) as i32 / 2).min(lowest),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [u8; 4] = [255; 4];

    fn paint(input: &str, view: View) -> Painter {
        let mut terminal = Terminal::new(3, 10, 0);
        let palette = Palette {
            foreground: Rgb::hex(0xffffff),
            cursor: Rgb::hex(0x00ff00),
            ..Palette::default()
        };
        terminal.set_palette(palette);
        terminal.feed(input.as_bytes());
        let mut painter = Painter::default();
        painter.set_font("monospace", 16);
        painter.set_terminal(Arc::new(Mutex::new(terminal)));
        painter.set_view(view);
        assert!(painter.paint(200.0, 100.0, 1.0, 0.0, 0.0, true).changed);
        painter
    }

    fn focused() -> View {
        View { focused: true, cursor_on: true, ..View::default() }
    }

    /// Top left corner and size of every rectangle in a colour.
    fn quads(painter: &Painter, color: [u8; 4]) -> Vec<[f32; 4]> {
        let corners = painter.vertices().chunks(4).filter(|quad| quad[0].color == color);
        corners.map(|q| [q[0].x, q[0].y, q[3].x - q[0].x, q[3].y - q[0].y]).collect()
    }

    #[test]
    fn an_empty_screen_is_background_and_cursor() {
        let painter = paint("", focused());
        let m = painter.metrics();
        assert_eq!(painter.vertices().len(), 8);
        let cursor = [0.0, 0.0, m.cell_width as f32, m.cell_height as f32];
        assert_eq!(quads(&painter, [0, 255, 0, 255]), [cursor]);
    }

    #[test]
    fn the_cursor_is_hollow_without_focus_and_can_be_hidden() {
        assert_eq!(quads(&paint("", View::default()), [0, 255, 0, 255]).len(), 4);
        assert_eq!(quads(&paint("\x1b[?25l", focused()), [0, 255, 0, 255]).len(), 0);
    }

    #[test]
    fn letters_become_one_rectangle_each() {
        assert_eq!(quads(&paint("ab c", focused()), WHITE).len(), 3);
        assert_eq!(quads(&paint("\x1b[8mab", focused()), WHITE).len(), 0);
    }

    #[test]
    fn neighbouring_backgrounds_are_joined() {
        let painter = paint("\x1b[48;2;1;2;3m   \x1b[48;2;4;5;6m \r\n", focused());
        let width = painter.metrics().cell_width as f32;
        let runs = quads(&painter, [1, 2, 3, 255]);
        assert_eq!(runs.len(), 1);
        assert!((runs[0][2] - 3.0 * width).abs() < 0.01);
        assert_eq!(quads(&painter, [4, 5, 6, 255]).len(), 1);
    }

    #[test]
    fn reverse_video_swaps_the_window_background() {
        let painter = paint("\x1b[?5h", focused());
        assert_eq!(quads(&painter, WHITE)[0], [0.0, 0.0, 200.0, 100.0]);
    }

    #[test]
    fn an_unfinished_frame_is_held_back() {
        let mut painter = paint("a", focused());
        let terminal = painter.terminal.clone().expect("set");
        terminal.lock().expect("lock").feed(b"\x1b[?2026hb");
        assert!(!painter.paint(200.0, 100.0, 1.0, 0.0, 0.0, false).changed);
        terminal.lock().expect("lock").feed(b"\x1b[?2026l");
        assert!(painter.paint(200.0, 100.0, 1.0, 0.0, 0.0, false).changed);
    }

    #[test]
    fn glyphs_land_on_whole_pixels_with_fractional_scaling() {
        let mut painter = paint("abc", focused());
        painter.paint(300.0, 150.0, 1.5, 10.5, 7.25, true);
        for vertex in painter.vertices() {
            let physical = vertex.x * 1.5 + 10.5;
            assert!((physical - physical.round()).abs() < 0.01, "{physical}");
        }
    }
}

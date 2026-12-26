// SPDX-License-Identifier: GPL-3.0-or-later
//! Gives escape sequences their meaning.
//!
//! [`Terminal`] owns the grid and everything around it: cursor, modes, colours
//! and selection. Its methods are spread over several files by topic:
//!
//! - `mod.rs`: the public interface, printing, and resetting
//! - `dispatch.rs`: which sequence calls which method
//! - `edit.rs`: moving the cursor, erasing, inserting and scrolling
//! - `modes.rs`: settings that are switched on and off
//! - `sgr.rs`: colours and attributes
//! - `osc.rs`: title, colour queries and clipboard
//! - `graphics.rs`: pictures, with the Kitty graphics protocol and Sixel
//! - `charset.rs`: the line-drawing character set
//! - `mirror.rs`: keeping a copy of a terminal in another process

mod charset;
mod dispatch;
mod edit;
mod graphics;
mod mirror;
mod modes;
mod osc;
mod sgr;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;

pub use mirror::{Mirror, Patch, Run, State, Update};
pub use modes::{Modes, MouseMode};

use crate::cell::{Cell, Flags, Underline};
use crate::color::{Color, Palette};
use crate::grid::{Grid, LineId, Position, Row};
use crate::image::Images;
use crate::input::KeyModes;
use crate::parser::Parser;
use crate::selection::{Granularity, Point, Selection};
use charset::Charsets;

/// A program that announces a frame but never finishes it may hold back
/// drawing for this long.
const SYNC_TIMEOUT: Duration = Duration::from_millis(150);

/// Most combining marks kept per cell, against "Zalgo" text.
const MAX_COMBINING: usize = 16;

/// Something the window has to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    /// The program set the window title.
    Title(String),
    /// The program put text on the clipboard.
    Copy(String),
    /// The program rang the bell.
    Bell,
}

/// Shape of the cursor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CursorShape {
    /// Covers the whole cell.
    #[default]
    Block,
    /// A line below the character.
    Underline,
    /// A line before the character.
    Bar,
}

/// Shape of the cursor and whether it blinks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct CursorStyle {
    /// The shape.
    pub shape: CursorShape,
    /// Whether it blinks.
    pub blink: bool,
}

/// Where new text goes and what it looks like.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Cursor {
    at: Position,
    /// The last column was just filled. The next character wraps first. The
    /// delay lets programs fill the last column without scrolling.
    pending_wrap: bool,
    /// New cells are copies of this one with a character put in.
    pen: Cell,
    charsets: Charsets,
}

/// What `ESC 7` saves.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Saved {
    cursor: Cursor,
    origin: bool,
}

/// One of the two screens. Full-screen programs use the alternate one, so
/// that the shell's output is still there when they exit.
#[derive(Debug, Serialize, Deserialize)]
struct Screen {
    grid: Grid,
    cursor: Cursor,
    saved: Saved,
    /// First and last row of the scroll region.
    top: usize,
    bottom: usize,
    /// Kitty keyboard flags. Programs push their own and pop them on exit.
    keyboard: Vec<u8>,
}

impl Screen {
    fn new(rows: usize, cols: usize, scrollback: usize) -> Self {
        let grid = Grid::new(rows, cols, scrollback);
        Self {
            bottom: grid.rows() - 1,
            grid,
            cursor: Cursor::default(),
            saved: Saved::default(),
            top: 0,
            keyboard: Vec::new(),
        }
    }

    fn resize(&mut self, rows: usize, cols: usize, reflow: bool) {
        self.cursor.at = self.grid.resize(rows, cols, self.cursor.at, reflow);
        self.cursor.pending_wrap = false;
        let saved = &mut self.saved.cursor.at;
        saved.row = saved.row.min(self.grid.rows() - 1);
        saved.col = saved.col.min(self.grid.cols() - 1);
        self.top = 0;
        self.bottom = self.grid.rows() - 1;
    }
}

/// A terminal: feed it bytes, then look at its cells.
///
/// ```
/// use extilon_core::terminal::Terminal;
///
/// let mut term = Terminal::new(24, 80, 1000);
/// term.feed(b"\x1b[31mhello");
/// assert_eq!(term.grid().row(0).cell(0).ch, 'h');
/// ```
#[derive(Debug, Serialize, Deserialize)]
pub struct Terminal {
    #[serde(skip)]
    parser: Parser,
    primary: Screen,
    alternate: Screen,
    on_alternate: bool,
    modes: Modes,
    /// Cursor chosen by the program, or `None` for the user's own.
    cursor_style: Option<CursorStyle>,
    default_cursor_style: CursorStyle,
    /// Colours in use. Programs can change them until the next reset.
    palette: Palette,
    /// Colours of the theme.
    theme_palette: Palette,
    tab_stops: Vec<bool>,
    title: String,
    title_stack: Vec<String>,
    /// Last printed character, for `CSI b`.
    last_char: Option<char>,
    /// Row where the shell last said a prompt starts.
    prompt: Option<LineId>,
    /// Top row of the view while scrolled up, or `None` to follow the output.
    #[serde(skip)]
    view_top: Option<LineId>,
    #[serde(skip)]
    selection: Option<Selection>,
    /// Size of one cell in pixels, for programs that ask.
    cell_size: (u16, u16),
    #[serde(skip)]
    replies: Vec<u8>,
    #[serde(skip)]
    events: Vec<Event>,
    /// Kitty keyboard flags, if this is a copy of another terminal. It only
    /// needs those in use, not the whole stack.
    keyboard_of_original: Option<u8>,
    /// Pictures from programs.
    images: Images,
    /// A Kitty picture that arrives in pieces.
    #[serde(skip)]
    graphics_pending: Option<graphics::Pending>,
    /// Kitty's `I=` numbers and the ids they were given.
    image_numbers: BTreeMap<u32, u32>,
    next_image_id: u32,
}

impl Terminal {
    /// Creates a terminal that keeps up to `scrollback` rows of history.
    pub fn new(rows: usize, cols: usize, scrollback: usize) -> Self {
        let primary = Screen::new(rows, cols, scrollback);
        let cols = primary.grid.cols();
        Self {
            parser: Parser::default(),
            primary,
            alternate: Screen::new(rows, cols, 0),
            on_alternate: false,
            modes: Modes::default(),
            cursor_style: None,
            default_cursor_style: CursorStyle::default(),
            palette: Palette::default(),
            theme_palette: Palette::default(),
            tab_stops: default_tab_stops(cols),
            title: String::new(),
            title_stack: Vec::new(),
            last_char: None,
            prompt: None,
            view_top: None,
            selection: None,
            cell_size: (0, 0),
            replies: Vec::new(),
            events: Vec::new(),
            keyboard_of_original: None,
            images: Images::default(),
            graphics_pending: None,
            image_numbers: BTreeMap::new(),
            next_image_id: 0,
        }
    }

    /// Processes output of the shell.
    pub fn feed(&mut self, bytes: &[u8]) {
        // The parser calls back into `self`, so it has to be moved out first.
        let mut parser = std::mem::take(&mut self.parser);
        parser.advance(self, bytes);
        self.parser = parser;
    }

    /// Answers to queries. The caller must send them to the shell.
    pub fn take_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// Things that happened since the last call.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    /// Changes the size. `cell_size` is the size of one cell in pixels.
    pub fn resize(&mut self, rows: usize, cols: usize, cell_size: (u16, u16)) {
        self.cell_size = cell_size;
        if (rows, cols) == (self.rows(), self.cols()) {
            return;
        }
        self.primary.resize(rows, cols, true);
        self.alternate.resize(rows, cols, false);
        self.tab_stops = default_tab_stops(self.cols());
        // Reflow gives rows new IDs, so anything that names one is void.
        self.selection = None;
        self.view_top = None;
        self.prompt = None;
    }

    /// Applies the colours of a theme.
    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette.clone();
        self.theme_palette = palette;
    }

    /// Sets the cursor that programs get unless they choose their own.
    pub fn set_default_cursor_style(&mut self, style: CursorStyle) {
        self.default_cursor_style = style;
    }

    /// Changes how many rows of history are kept.
    pub fn set_scrollback(&mut self, rows: usize) {
        self.primary.grid.set_max_scrollback(rows);
    }

    /// Number of rows on the screen.
    pub fn rows(&self) -> usize {
        self.grid().rows()
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.grid().cols()
    }

    /// The grid that is showing.
    pub fn grid(&self) -> &Grid {
        &self.screen().grid
    }

    /// The colours in use.
    pub fn palette(&self) -> &Palette {
        &self.palette
    }

    /// The settings in use.
    pub fn modes(&self) -> &Modes {
        &self.modes
    }

    /// The settings that change what keys send.
    pub fn key_modes(&self) -> KeyModes {
        KeyModes {
            app_cursor: self.modes.app_cursor,
            newline: self.modes.newline,
            kitty: self
                .keyboard_of_original
                .or_else(|| self.screen().keyboard.last().copied())
                .unwrap_or(0),
        }
    }

    /// Title set by the program, or an empty string.
    pub fn title(&self) -> &str {
        &self.title
    }

    /// Whether a full-screen program is on the alternate screen.
    pub fn is_alternate(&self) -> bool {
        self.on_alternate
    }

    /// Whether the program is in the middle of drawing a frame, which should
    /// not be shown yet.
    pub fn is_synchronizing(&self) -> bool {
        self.modes.sync_since.is_some_and(|since| since.elapsed() < SYNC_TIMEOUT)
    }

    /// Cursor position on the screen, whether or not it is visible.
    pub fn cursor(&self) -> Position {
        self.screen().cursor.at
    }

    /// Shape of the cursor.
    pub fn cursor_style(&self) -> CursorStyle {
        self.cursor_style.unwrap_or(self.default_cursor_style)
    }

    // --- Scrolling the view -------------------------------------------------

    /// ID of the row at the top of the window.
    pub fn view_top(&self) -> LineId {
        let bottom = self.grid().line_id(0);
        self.view_top.map_or(bottom, |top| top.clamp(self.grid().line_ids().start, bottom))
    }

    /// Number of rows the view is scrolled up from the newest output.
    pub fn view_offset(&self) -> usize {
        (self.grid().line_id(0) - self.view_top()) as usize
    }

    /// Scrolls the view. Positive numbers go back in time.
    pub fn scroll_view(&mut self, rows: isize) {
        let offset = self.view_offset().saturating_add_signed(rows).min(self.grid().scrollback());
        self.view_top = (offset > 0).then(|| self.grid().line_id(0) - offset as LineId);
    }

    /// Returns to the newest output.
    pub fn scroll_to_bottom(&mut self) {
        self.view_top = None;
    }

    // --- Selection ----------------------------------------------------------

    /// The selected range.
    pub fn selection(&self) -> Option<&Selection> {
        self.selection.as_ref()
    }

    /// Starts a selection at a row of the view and a column.
    pub fn start_selection(&mut self, row: usize, col: usize, granularity: Granularity) {
        let point = self.view_point(row, col);
        self.selection = Some(Selection::new(self.grid(), point, granularity));
    }

    /// Stretches the selection to a row of the view and a column.
    pub fn extend_selection(&mut self, row: usize, col: usize) {
        let point = self.view_point(row, col);
        if let Some(mut selection) = self.selection {
            selection.extend(self.grid(), point);
            self.selection = Some(selection);
        }
    }

    /// Removes the selection.
    pub fn clear_selection(&mut self) {
        self.selection = None;
    }

    /// The selected text, or `None` if there is nothing to copy.
    pub fn selected_text(&self) -> Option<String> {
        self.selection.map(|s| s.text(self.grid())).filter(|text| !text.is_empty())
    }

    fn view_point(&self, row: usize, col: usize) -> Point {
        let row = row.min(self.rows() - 1);
        Point { line: self.view_top() + row as LineId, col: col.min(self.cols() - 1) }
    }

    /// The cell at a row of the view and a column.
    pub fn view_cell(&self, row: usize, col: usize) -> Option<&Cell> {
        self.grid().line(self.view_top() + row as LineId).map(|line| line.cell(col))
    }

    /// Whether any visible text in the view blinks, so that the window has to
    /// keep switching it on and off.
    pub fn view_blinks(&self) -> bool {
        let top = self.view_top();
        (0..self.rows()).filter_map(|row| self.grid().line(top + row as LineId)).any(|line| {
            line.cells.iter().any(|cell| {
                cell.flags.contains(Flags::BLINK)
                    && !cell.flags.contains(Flags::HIDDEN)
                    && (cell.ch != ' ' || cell.flags.underline() != Underline::None)
            })
        })
    }

    // --- Text from Extilon itself -------------------------------------------

    /// Inserts finished rows above the prompt, without telling the shell.
    ///
    /// The shell only ever moves its cursor relative to where it is, so it does
    /// not notice. Returns false on the alternate screen, where the program
    /// does know where everything is.
    pub fn insert_above_prompt(&mut self, rows: Vec<Row>) -> bool {
        if self.on_alternate {
            return false;
        }
        let cursor = self.primary.cursor.at.row;
        // Without shell integration, assume a prompt of one logical line.
        let mut at = cursor;
        while at > 0 && self.primary.grid.row(at - 1).wrapped {
            at -= 1;
        }
        let marked = self.prompt.and_then(|id| id.checked_sub(self.primary.grid.line_id(0)));
        if let Some(row) = marked.map(|row| row as usize).filter(|row| *row <= cursor) {
            at = row;
        }
        let count = rows.len() as LineId;
        self.primary.cursor.at.row = self.primary.grid.insert_rows(at, rows, cursor);
        self.prompt = self.prompt.map(|id| id + count);
        self.selection = None;
        true
    }

    // --- Shared by the other files ------------------------------------------

    fn screen(&self) -> &Screen {
        if self.on_alternate { &self.alternate } else { &self.primary }
    }

    fn screen_mut(&mut self) -> &mut Screen {
        if self.on_alternate { &mut self.alternate } else { &mut self.primary }
    }

    fn reply(&mut self, text: &str) {
        self.replies.extend_from_slice(text.as_bytes());
    }

    /// Switches screens. `save` is the behaviour of mode 1049, which also saves
    /// the cursor and starts with a cleared alternate screen.
    fn switch_screen(&mut self, to_alternate: bool, save: bool) {
        if to_alternate == self.on_alternate {
            return;
        }
        if to_alternate && save {
            self.save_cursor();
        }
        let cursor = self.screen().cursor.clone();
        self.on_alternate = to_alternate;
        self.screen_mut().cursor = cursor;
        self.selection = None;
        self.view_top = None;
        if to_alternate {
            self.alternate.keyboard.clear();
            self.erase_rows(0, self.rows());
        } else if save {
            self.restore_cursor();
        }
    }

    fn save_cursor(&mut self) {
        let origin = self.modes.origin;
        let screen = self.screen_mut();
        screen.saved = Saved { cursor: screen.cursor.clone(), origin };
    }

    fn restore_cursor(&mut self) {
        let screen = self.screen_mut();
        screen.cursor = screen.saved.cursor.clone();
        self.modes.origin = self.screen().saved.origin;
    }

    /// `CSI ! p`: back to normal settings, with the text left alone.
    fn soft_reset(&mut self) {
        self.modes = Modes { mouse: self.modes.mouse, ..Modes::default() };
        self.cursor_style = None;
        self.reset_margins();
        let screen = self.screen_mut();
        screen.cursor.pen = Cell::default();
        screen.cursor.charsets = Charsets::default();
        screen.saved = Saved::default();
        screen.keyboard.clear();
    }

    /// `ESC c`: everything back to the start, apart from the scrollback.
    fn full_reset(&mut self) {
        self.switch_screen(false, false);
        self.modes = Modes::default();
        self.soft_reset();
        self.palette = self.theme_palette.clone();
        self.tab_stops = default_tab_stops(self.cols());
        self.selection = None;
        self.images.clear();
        self.graphics_pending = None;
        self.erase_rows(0, self.rows());
        self.move_to(0, 0);
    }

    // --- Printing -----------------------------------------------------------

    /// Fast path for most output: writes as much ASCII as fits on this row.
    /// Returns how many characters it took, which is 0 in any unusual case.
    fn print_ascii(&mut self, text: &[u8]) -> usize {
        let (insert, autowrap) = (self.modes.insert, self.modes.autowrap);
        let Screen { grid, cursor, .. } = self.screen_mut();
        if insert || cursor.pending_wrap || !cursor.charsets.is_plain() {
            return 0;
        }
        let from = cursor.at.col;
        let count = text.len().min(grid.cols() - from);
        let row = &mut grid.row_mut(cursor.at.row).cells;
        clear_wide_halves(row, from, from + count);
        for (cell, byte) in row[from..].iter_mut().zip(&text[..count]) {
            cell.clone_from(&cursor.pen);
            cell.ch = char::from(*byte);
        }
        cursor.at.col += count;
        if cursor.at.col == row.len() {
            cursor.at.col -= 1;
            cursor.pending_wrap = autowrap;
        }
        if let Some(last) = text[..count].last() {
            self.last_char = Some(char::from(*last));
        }
        count
    }

    fn print_char(&mut self, ch: char) {
        let charsets = &mut self.screen_mut().cursor.charsets;
        let ch = if charsets.is_plain() { ch } else { charsets.map(ch) };
        // ASCII is most of all text, and the table lookup is slow.
        let width = if ch.is_ascii() { 1 } else { ch.width().unwrap_or(0) };
        if width == 0 {
            self.combine(ch);
            return;
        }
        self.last_char = Some(ch);
        let (cols, insert, autowrap) = (self.cols(), self.modes.insert, self.modes.autowrap);

        if self.screen().cursor.pending_wrap && autowrap {
            self.wrap_line();
        }
        if width == 2 && self.screen().cursor.at.col + 1 >= cols {
            if cols < 2 || !autowrap {
                return;
            }
            let Screen { grid, cursor, .. } = self.screen_mut();
            let row = &mut grid.row_mut(cursor.at.row).cells;
            clear_wide_halves(row, cursor.at.col, cols);
            row[cursor.at.col] = Cell { flags: Flags::WRAP_SPACER, ..Cell::blank(cursor.pen.bg) };
            self.wrap_line();
        }
        if insert {
            self.insert_blank(width);
        }

        let Screen { grid, cursor, .. } = self.screen_mut();
        let col = cursor.at.col;
        let row = &mut grid.row_mut(cursor.at.row).cells;
        clear_wide_halves(row, col, col + width);
        // Reusing the cell keeps this loop free of allocations.
        row[col].clone_from(&cursor.pen);
        row[col].ch = ch;
        if width == 2 {
            row[col].flags.insert(Flags::WIDE);
            row[col + 1].clone_from(&cursor.pen);
            row[col + 1].flags.insert(Flags::WIDE_SPACER);
        }
        if col + width < cols {
            cursor.at.col += width;
        } else {
            cursor.at.col = cols - 1;
            cursor.pending_wrap = autowrap;
        }
    }

    fn wrap_line(&mut self) {
        let Screen { grid, cursor, .. } = self.screen_mut();
        grid.row_mut(cursor.at.row).wrapped = true;
        cursor.at.col = 0;
        self.line_feed();
    }

    /// Adds an accent or similar mark to the character before the cursor.
    fn combine(&mut self, mark: char) {
        let Screen { grid, cursor, .. } = self.screen_mut();
        let Position { row, mut col } = cursor.at;
        if !cursor.pending_wrap {
            let Some(before) = col.checked_sub(1) else { return };
            col = before;
        }
        let cells = &mut grid.row_mut(row).cells;
        if cells[col].flags.contains(Flags::WIDE_SPACER) && col > 0 {
            col -= 1;
        }
        let combining = &mut cells[col].extra_mut().combining;
        if combining.chars().count() < MAX_COMBINING {
            combining.push(mark);
        }
    }
}

/// Overwriting half of a wide character must not leave the other half behind.
/// Clears the partners of cells `from..to` that lie outside that range.
fn clear_wide_halves(row: &mut [Cell], from: usize, to: usize) {
    if from > 0 && row.get(from).is_some_and(|cell| cell.flags.contains(Flags::WIDE_SPACER)) {
        row[from - 1] = Cell::blank(row[from - 1].bg);
    }
    if let Some(after) = row.get_mut(to).filter(|cell| cell.flags.contains(Flags::WIDE_SPACER)) {
        *after = Cell::blank(after.bg);
    }
}

fn default_tab_stops(cols: usize) -> Vec<bool> {
    (0..cols).map(|col| col % 8 == 0 && col > 0).collect()
}

/// Blank cells keep the background that is in use.
fn eraser(cursor: &Cursor) -> Color {
    cursor.pen.bg
}

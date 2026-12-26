// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeps a copy of a terminal in another process.
//!
//! The daemon owns the real [`Terminal`], and every window has a copy to draw.
//! On the daemon's side, a [`Mirror`] remembers what one window has seen.
//! [`Mirror::update`] compares that with the terminal and gives an [`Update`]
//! with the difference, which the window hands to [`Terminal::apply`].
//!
//! Comparing costs a little time per update, but nothing else has to keep track
//! of changes, so none can be forgotten. It relies on two facts about the grid:
//! a row keeps its [`LineId`] when it scrolls, and rows that are already in the
//! scrollback never change.
//!
//! The first update holds the screen, and the scrollback follows in pieces,
//! newest first, whenever the screen is quiet. So a window can be drawn before
//! its long history has arrived, and a program that prints a lot does not have
//! to wait for text that nobody could read anyway.

use std::collections::BTreeSet;
use std::ops::Range;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{CursorStyle, Modes, Terminal};
use crate::cell::{Cell, Extra, Flags};
use crate::color::{Color, Palette};
use crate::grid::{Grid, LineId, Position, Row};
use crate::image::Picture;

/// Rows of scrollback in one update. Keeps single messages small, so that a
/// long history does not hold up what happens on the screen.
const HISTORY_ROWS: usize = 1000;

/// If more rows than this went by since the last update, only the screen is
/// sent, and the scrollback again later. Sending every row of a fast program
/// would take longer than the program itself.
const MAX_JUMP: LineId = 250;

/// Changed cells with at most this many unchanged ones between them travel
/// together, because starting another patch costs about as much.
const JOIN_GAP: usize = 8;

/// Neighbouring cells that look the same.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    /// One character per cell.
    pub text: String,
    /// Text colour.
    pub fg: Color,
    /// Background colour.
    pub bg: Color,
    /// Attributes and markers.
    pub flags: Flags,
    /// Rare data. A cell that has some is a run of its own.
    pub extra: Option<Box<Extra>>,
}

/// New cells for a part of a row.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Patch {
    /// The row.
    pub line: LineId,
    /// Column of the first new cell.
    pub col: usize,
    /// The cells.
    pub runs: Vec<Run>,
    /// Whether the text of this row continues on the next one.
    pub wrapped: bool,
}

/// What changes rarely, and is only sent when it does.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct State {
    /// Title set by the program.
    pub title: String,
    /// Settings that programs switch on and off.
    pub modes: Modes,
    /// Kitty keyboard flags.
    pub keyboard: u8,
    /// Shape of the cursor.
    pub cursor_style: CursorStyle,
}

/// Everything that is different from the last update.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Update {
    /// Whether this is about the alternate screen, which then also shows.
    pub alternate: bool,
    /// Whether to forget all rows of that screen first.
    pub restart: bool,
    /// Rows and columns of the screen.
    pub size: (usize, usize),
    /// The oldest row that still exists.
    pub first: LineId,
    /// The top row of the screen.
    pub top: LineId,
    /// Where the cursor is on the screen.
    pub cursor: Position,
    /// Changed cells.
    pub patches: Vec<Patch>,
    /// Rows of scrollback before those that were already sent, newest first.
    /// Their `line` is where they belong and `col` is 0.
    pub history: Vec<Patch>,
    /// The rare things, if any of them changed.
    pub state: Option<State>,
    /// The colours, if they changed.
    pub palette: Option<Box<Palette>>,
    /// Pictures that the cells in this update show and the window does not
    /// have yet, by key.
    pub pictures: Vec<(u64, Arc<Picture>)>,
}

/// What a window knows about one of the two screens.
#[derive(Debug, Default)]
struct Seen {
    /// The numbering of the rows, see [`Grid::numbering`].
    numbering: u64,
    cols: usize,
    first: LineId,
    top: LineId,
    rows: Vec<Row>,
    /// The oldest row that was sent.
    oldest: LineId,
}

/// Remembers what one window has seen of one terminal.
#[derive(Debug, Default)]
pub struct Mirror {
    /// The normal and the alternate screen.
    screens: [Option<Seen>; 2],
    alternate: bool,
    cursor: Position,
    state: Option<State>,
    palette: Option<Box<Palette>>,
    /// The keys of the pictures that the window has.
    pictures: BTreeSet<u64>,
}

impl Mirror {
    /// The difference between the terminal and what the window has seen, or
    /// `None` if there is none. The window has to get every update, in order.
    ///
    /// Call this again until it gives `None`: a long history takes several.
    pub fn update(&mut self, terminal: &Terminal) -> Option<Update> {
        let grid = terminal.grid();
        let alternate = terminal.is_alternate();
        let screen = &mut self.screens[usize::from(alternate)];

        let (first, top) = (grid.line_ids().start, grid.line_id(0));
        // A taller window takes rows back out of the scrollback, where they
        // may have changed unnoticed. That is rare enough to start over.
        let known = screen.as_ref().is_some_and(|seen| {
            seen.numbering == grid.numbering()
                && seen.cols == grid.cols()
                && (seen.top..=seen.top + MAX_JUMP).contains(&top)
        });
        if !known {
            *screen = Some(Seen {
                numbering: grid.numbering(),
                cols: grid.cols(),
                first,
                top,
                rows: Vec::new(),
                oldest: top,
            });
        }
        let seen = screen.as_mut()?;
        let moved = !known || (seen.first, seen.top, seen.rows.len()) != (first, top, grid.rows());
        let patches = seen.compare(grid);

        let state = State {
            title: terminal.title.clone(),
            modes: Modes { sync_since: None, ..terminal.modes.clone() },
            keyboard: terminal.key_modes().kitty,
            cursor_style: terminal.cursor_style(),
        };
        let state = (self.state.as_ref() != Some(&state)).then_some(state);
        let palette = (self.palette.as_deref() != Some(&terminal.palette))
            .then(|| Box::new(terminal.palette.clone()));
        let cursor = terminal.cursor();

        let changed = moved
            || !patches.is_empty()
            || state.is_some()
            || palette.is_some()
            || cursor != self.cursor
            || alternate != self.alternate;
        let history = if changed { Vec::new() } else { seen.older(grid) };
        if !changed && history.is_empty() {
            return None;
        }
        (self.alternate, self.cursor) = (alternate, cursor);
        self.state = state.clone().or(self.state.take());
        self.palette = palette.clone().or(self.palette.take());
        let mut pictures = Vec::new();
        for run in patches.iter().chain(&history).flat_map(|patch| &patch.runs) {
            let Some(tile) = run.extra.as_ref().and_then(|extra| extra.picture) else { continue };
            if !self.pictures.contains(&tile.key)
                && let Some(picture) = terminal.images.get(tile.key)
            {
                self.pictures.insert(tile.key);
                pictures.push((tile.key, Arc::clone(picture)));
            }
        }
        Some(Update {
            alternate,
            restart: !known,
            size: (grid.rows(), grid.cols()),
            first,
            top,
            cursor,
            patches,
            history,
            state,
            palette,
            pictures,
        })
    }
}

impl Seen {
    /// Finds the changed cells, and remembers the screen as it is now.
    fn compare(&mut self, grid: &Grid) -> Vec<Patch> {
        let mut patches = Vec::new();
        // Rows that were on the screen and have scrolled out of it since may
        // have changed before they did.
        for line in self.top.max(grid.line_ids().start)..grid.line_ids().end {
            let Some(row) = grid.line(line) else { continue };
            let old = self.rows.get((line - self.top) as usize);
            let new_row = old.is_none();
            let old = old.unwrap_or(const { &Row { cells: Vec::new(), wrapped: false } });
            let ranges = changes(old, row, grid.cols());
            if ranges.is_empty() && (new_row || old.wrapped != row.wrapped) {
                patches.push(patch(line, row, 0..0));
            }
            patches.extend(ranges.into_iter().map(|range| patch(line, row, range)));
        }
        (self.first, self.top) = (grid.line_ids().start, grid.line_id(0));
        self.rows.resize_with(grid.rows(), Row::default);
        for (index, seen) in self.rows.iter_mut().enumerate() {
            // Copies into the old cells, which saves allocating new ones.
            seen.cells.clone_from(&grid.row(index).cells);
            seen.wrapped = grid.row(index).wrapped;
        }
        patches
    }

    /// The next piece of scrollback that the window does not have yet.
    fn older(&mut self, grid: &Grid) -> Vec<Patch> {
        let from = grid.line_ids().start;
        let lines = (from..self.oldest).rev().take(HISTORY_ROWS);
        let rows: Vec<Patch> = lines
            .filter_map(|line| grid.line(line).map(|row| patch(line, row, 0..row.used())))
            .collect();
        self.oldest = self.oldest.saturating_sub(rows.len() as LineId).max(from);
        rows
    }
}

/// The columns in which two rows differ.
fn changes(old: &Row, new: &Row, cols: usize) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for col in 0..cols {
        if old.cell(col) == new.cell(col) {
            continue;
        }
        match ranges.last_mut() {
            Some(last) if col - last.end <= JOIN_GAP => last.end = col + 1,
            _ => ranges.push(col..col + 1),
        }
    }
    ranges
}

fn patch(line: LineId, row: &Row, range: Range<usize>) -> Patch {
    let mut runs: Vec<Run> = Vec::new();
    for col in range.clone() {
        let cell = row.cell(col);
        match runs.last_mut() {
            Some(run) if run.continues_with(cell) => run.text.push(cell.ch),
            _ => runs.push(Run {
                text: cell.ch.into(),
                fg: cell.fg,
                bg: cell.bg,
                flags: cell.flags,
                extra: cell.extra.clone(),
            }),
        }
    }
    Patch { line, col: range.start, runs, wrapped: row.wrapped }
}

impl Run {
    fn continues_with(&self, cell: &Cell) -> bool {
        (self.fg, self.bg, self.flags) == (cell.fg, cell.bg, cell.flags)
            && self.extra.is_none()
            && cell.extra.is_none()
    }

    fn cells(&self) -> impl Iterator<Item = Cell> {
        self.text.chars().map(|ch| Cell {
            ch,
            fg: self.fg,
            bg: self.bg,
            flags: self.flags,
            extra: self.extra.clone(),
        })
    }
}

impl Patch {
    /// Turns finished rows into patches, to send them for another purpose than
    /// an update. The rows are numbered from 0.
    pub fn from_rows(rows: &[Row]) -> Vec<Self> {
        let lines = rows.iter().enumerate();
        lines.map(|(line, row)| patch(line as LineId, row, 0..row.used())).collect()
    }

    /// The opposite of [`Self::from_rows`].
    pub fn into_row(self) -> Row {
        let mut row = Row::default();
        self.write_to(&mut row);
        row
    }

    fn write_to(&self, row: &mut Row) {
        let count: usize = self.runs.iter().map(|run| run.text.chars().count()).sum();
        if row.cells.len() < self.col + count {
            row.cells.resize(self.col + count, Cell::default());
        }
        let cells = self.runs.iter().flat_map(Run::cells);
        row.cells[self.col..].iter_mut().zip(cells).for_each(|(old, new)| *old = new);
        row.wrapped = self.wrapped;
    }
}

impl Terminal {
    /// Changes this copy of a terminal to match the original.
    ///
    /// Scrolling the view and selecting text stay a matter of the copy, so two
    /// windows can look at different places of the same terminal.
    pub fn apply(&mut self, update: Update) {
        if update.size.1 != self.cols() || update.alternate != self.on_alternate {
            // The rows that these name have new IDs, or do not show any more.
            self.selection = None;
            self.view_top = None;
        }
        self.on_alternate = update.alternate;
        for (key, picture) in update.pictures {
            self.images.insert(key, picture);
        }
        let screen = self.screen_mut();
        screen.grid.follow(update.size, update.first, update.top, update.restart);
        for patch in update.history {
            screen.grid.push_older(patch.into_row());
        }
        for patch in update.patches {
            if let Some(row) = screen.grid.line_mut(patch.line) {
                patch.write_to(row);
            }
        }
        let limit = |at: usize, size: usize| at.min(size.saturating_sub(1));
        screen.cursor.at = Position {
            row: limit(update.cursor.row, update.size.0),
            col: limit(update.cursor.col, update.size.1),
        };
        if let Some(state) = update.state {
            self.title = state.title;
            self.modes = state.modes;
            self.cursor_style = Some(state.cursor_style);
            self.keyboard_of_original = Some(state.keyboard);
        }
        if let Some(palette) = update.palette {
            self.palette = *palette;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Panics if the copy looks different from the original anywhere.
    fn compare(original: &Terminal, copy: &Terminal, step: &str) {
        let (a, b) = (original.grid(), copy.grid());
        assert_eq!((a.rows(), a.cols()), (b.rows(), b.cols()), "size after {step}");
        assert_eq!(a.line_ids(), b.line_ids(), "rows after {step}");
        for line in a.line_ids() {
            let (x, y) = (a.line(line).expect("exists"), b.line(line).expect("exists"));
            assert_eq!(x.wrapped, y.wrapped, "row {line} after {step}");
            for col in 0..a.cols() {
                assert_eq!(x.cell(col), y.cell(col), "row {line}, column {col} after {step}");
            }
        }
        assert_eq!(original.cursor(), copy.cursor(), "cursor after {step}");
        assert_eq!(original.is_alternate(), copy.is_alternate());
        assert_eq!(original.modes(), copy.modes());
        assert_eq!(original.key_modes(), copy.key_modes());
        assert_eq!(original.title(), copy.title());
        assert_eq!(original.palette(), copy.palette());
        assert_eq!(original.cursor_style(), copy.cursor_style());
    }

    fn sync(original: &Terminal, mirror: &mut Mirror, copy: &mut Terminal) -> usize {
        let updates = std::iter::from_fn(|| mirror.update(original));
        updates.map(|update| copy.apply(update)).count()
    }

    #[test]
    fn a_copy_follows_everything() {
        let steps = [
            "hello\r\n\x1b[1;31mred\x1b[0m 漢字 e\u{301}\r\n",
            "a line that is much longer than the screen is wide, so it wraps\r\n",
            "1\r\n2\r\n3\r\n4\r\n5\r\n6\r\n7\r\n8\r\n9\r\n",
            "\x1b[2;4r\x1b[2;1Hx\n\n\n\x1b[r",
            "\x1b[1;1H\x1b[2L\x1b[3;3Hyy\x1b[1P\x1b[2@",
            "\x1b]2;title\x07\x1b[?1h\x1b[?2004h\x1b[5 q\x1b[=5u",
            "\x1b[?1049h\x1b[2J\x1b[1;1Hfull screen\x1b[44m\x1b[K",
            "\x1b[2;1Hmore\x1b[?1049l",
            "back\r\n\x1b]4;1;#123456\x07",
            "\x1b[2J\x1b[H\x1b[45mmagenta\x1b[J\x1b[0m",
            "\x1b[3J",
            "a\r\nb\r\nc\r\nd\r\ne\r\nf\r\ng\r\n\x1bc",
        ];
        let mut original = Terminal::new(5, 20, 8);
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        for (index, step) in steps.iter().enumerate() {
            original.feed(step.as_bytes());
            sync(&original, &mut mirror, &mut copy);
            compare(&original, &copy, &format!("step {index}"));
        }
        assert_eq!(sync(&original, &mut mirror, &mut copy), 0, "nothing changed");
    }

    #[test]
    fn a_copy_gets_each_picture_once() {
        let mut original = Terminal::new(4, 10, 8);
        original.resize(4, 10, (2, 2));
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        // A red 2x2 Sixel picture, twice.
        original.feed(b"\x1bPq#1;2;100;0;0#1!2B\x1b\\\x1b[5G\x1bPq#1!2B\x1b\\");
        let updates: Vec<Update> = std::iter::from_fn(|| mirror.update(&original)).collect();
        let sent: usize = updates.iter().map(|update| update.pictures.len()).sum();
        assert_eq!(sent, 2);
        updates.into_iter().for_each(|update| copy.apply(update));
        compare(&original, &copy, "pictures");
        let tile = copy.grid().row(0).cell(0).extra.as_ref().and_then(|extra| extra.picture);
        let key = tile.expect("a tile").key;
        assert_eq!(copy.images().get(key).expect("arrived").pixel(1, 1), [255, 0, 0, 255]);

        original.feed(b"\r\n\n");
        let again = std::iter::from_fn(|| mirror.update(&original));
        assert_eq!(again.map(|update| update.pictures.len()).sum::<usize>(), 0);
    }

    #[test]
    fn a_copy_follows_random_output_and_new_sizes() {
        // A plain random number generator, so that a failure can be repeated.
        let mut seed = 0x2545_f491_4f6c_dd1d_u64;
        let mut random = |below: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % below as u64) as usize
        };
        let mut original = Terminal::new(6, 16, 20);
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        for step in 0..4000 {
            let (a, b) = (random(9) + 1, random(18) + 1);
            let text = match random(16) {
                0 => format!("\x1b[{a};{b}H"),
                1 => format!("\x1b[{a}S"),
                2 => format!("\x1b[{a}T"),
                3 => format!("\x1b[{a}L"),
                4 => format!("\x1b[{a}M"),
                5 => format!("\x1b[{};{}r", a.min(4), a.min(4) + 2),
                6 => format!("\x1b[4{}m\x1b[K", a % 8),
                7 => "\x1b[r\x1b[m".into(),
                8 => format!("\x1b[{}J", a % 4),
                9 if a == 1 => "\x1b[?1049h".into(),
                9 => "\x1b[?1049l".into(),
                10 => "漢字かな".into(),
                11 => "\r\n".repeat(b),
                12 if a < 4 => {
                    original.resize(a + 3, b + 4, (0, 0));
                    String::new()
                }
                _ => "word ".repeat(a),
            };
            original.feed(text.as_bytes());
            // Usually several things happen between two updates.
            if random(3) == 0 {
                sync(&original, &mut mirror, &mut copy);
                compare(&original, &copy, &format!("step {step}, {text:?}"));
            }
        }
    }

    #[test]
    fn only_changed_cells_are_sent() {
        let mut original = Terminal::new(24, 80, 100);
        original.feed(b"\x1b[5;1Hsome text that stays\x1b[5;60Hold");
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        sync(&original, &mut mirror, &mut copy);

        original.feed(b"\x1b[5;1HS\x1b[5;60HN");
        let update = mirror.update(&original).expect("a change");
        let sent: Vec<_> =
            update.patches.iter().map(|p| (p.line, p.col, p.runs[0].text.as_str())).collect();
        assert_eq!(sent, [(4, 0, "S"), (4, 59, "N")]);
        assert!(update.state.is_none() && update.palette.is_none() && !update.restart);
    }

    #[test]
    fn the_screen_comes_before_a_long_history() {
        let mut original = Terminal::new(4, 10, 5000);
        for line in 0..3000 {
            original.feed(format!("{line}\r\n").as_bytes());
        }
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        let first = mirror.update(&original).expect("the first update");
        assert!(first.history.is_empty());
        copy.apply(first);
        assert_eq!(copy.grid().row(2).cell(0).ch, '2');

        // Output while the history is still on its way.
        copy.apply(mirror.update(&original).expect("some history"));
        original.feed(b"new\r\nlines\r\n");
        assert_eq!(sync(&original, &mut mirror, &mut copy), 3);
        compare(&original, &copy, "the whole history");
    }

    #[test]
    fn a_flood_sends_the_screen_and_keeps_the_view() {
        let mut original = Terminal::new(4, 10, 5000);
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        original.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        sync(&original, &mut mirror, &mut copy);
        copy.scroll_view(1);

        original.feed("flood\r\n".repeat(2000).as_bytes());
        let update = mirror.update(&original).expect("a change");
        assert!(update.restart && update.patches.len() <= 4);
        copy.apply(update);
        sync(&original, &mut mirror, &mut copy);
        compare(&original, &copy, "the flood");
        assert_eq!(copy.view_cell(0, 0).map(|cell| cell.ch), Some('o'));
    }

    #[test]
    fn the_view_and_the_selection_belong_to_the_copy() {
        let mut original = Terminal::new(3, 10, 50);
        original.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let (mut mirror, mut copy) = (Mirror::default(), Terminal::new(1, 1, 0));
        sync(&original, &mut mirror, &mut copy);
        copy.scroll_view(2);
        copy.start_selection(0, 0, crate::selection::Granularity::Word);

        original.feed(b"\r\nsix");
        sync(&original, &mut mirror, &mut copy);
        assert_eq!(copy.view_offset(), 3);
        assert_eq!(copy.selected_text().as_deref(), Some("one"));
    }

    #[test]
    fn rows_survive_being_sent_on_their_own() {
        let mut terminal = Terminal::new(2, 10, 0);
        terminal.feed("\x1b[1mbold\x1b[0m 字".as_bytes());
        let rows = [terminal.grid().row(0).clone(), terminal.grid().row(1).clone()];
        let copies = Patch::from_rows(&rows).into_iter().map(Patch::into_row);
        for (row, copy) in rows.iter().zip(copies) {
            assert!((0..10).all(|col| row.cell(col) == copy.cell(col)));
        }
    }
}

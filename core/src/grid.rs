// SPDX-License-Identifier: GPL-3.0-or-later
//! The grid: every row of the screen and of the scrollback above it.
//!
//! Both live in one queue. The last `rows` entries are the *screen*, and what
//! is above them is scrollback:
//!
//! ```text
//!   lines[0]            oldest scrollback row
//!   ...
//!   lines[start()]      top row of the screen
//!   ...
//!   lines[len - 1]      bottom row of the screen
//! ```
//!
//! Scrolling the screen by one row is then just adding a row at the end. The
//! old top row becomes scrollback without being moved.
//!
//! Rows are addressed in two ways. A *screen row* counts from the top of the
//! screen and is what escape sequences use. A [`LineId`] names one row for as
//! long as it exists, however far it scrolls, and is what selections use.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use crate::cell::{Cell, Flags};
use crate::color::Color;

/// Names a row for its whole life. Later rows have larger numbers.
pub type LineId = u64;

/// One row of cells.
///
/// Rows on the screen are always full width. Scrollback rows lose their empty
/// tail, which saves most of the memory, so read cells with [`Row::cell`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Row {
    /// The cells, from left to right.
    pub cells: Vec<Cell>,
    /// Whether the text continues on the next row because it did not fit.
    pub wrapped: bool,
}

static BLANK: Cell = Cell::blank(Color::Default);

impl Row {
    fn blank(cols: usize, bg: Color) -> Self {
        Self { cells: vec![Cell::blank(bg); cols], wrapped: false }
    }

    /// The cell at `col`, or an empty one beyond the end of the row.
    pub fn cell(&self, col: usize) -> &Cell {
        self.cells.get(col).unwrap_or(&BLANK)
    }

    /// Number of cells up to the last one that is not empty.
    pub fn used(&self) -> usize {
        self.cells.iter().rposition(|cell| !cell.is_blank()).map_or(0, |last| last + 1)
    }
}

/// A position on the screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Position {
    /// Row, counted from the top of the screen.
    pub row: usize,
    /// Column, counted from the left.
    pub col: usize,
}

/// The screen and its scrollback.
#[derive(Debug, Serialize, Deserialize)]
pub struct Grid {
    lines: VecDeque<Row>,
    rows: usize,
    cols: usize,
    max_scrollback: usize,
    /// Number of rows that were ever dropped from the top of the scrollback.
    /// Row `i` of `lines` has the ID `dropped + i`.
    dropped: LineId,
    /// Counts how often the rows got new IDs, which only reflow does.
    renumbered: u64,
}

impl Grid {
    /// Creates an empty screen. Sizes of zero are raised to one.
    pub fn new(rows: usize, cols: usize, max_scrollback: usize) -> Self {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let lines =
            std::iter::repeat_with(|| Row::blank(cols, Color::Default)).take(rows).collect();
        Self { lines, rows, cols, max_scrollback, dropped: 0, renumbered: 0 }
    }

    /// Number of rows on the screen.
    pub fn rows(&self) -> usize {
        self.rows
    }

    /// Number of columns.
    pub fn cols(&self) -> usize {
        self.cols
    }

    /// Number of rows above the screen.
    pub fn scrollback(&self) -> usize {
        self.lines.len() - self.rows
    }

    fn start(&self) -> usize {
        self.scrollback()
    }

    /// A row of the screen.
    pub fn row(&self, row: usize) -> &Row {
        &self.lines[self.start() + row]
    }

    /// A row of the screen, to change it.
    pub fn row_mut(&mut self, row: usize) -> &mut Row {
        let start = self.start();
        &mut self.lines[start + row]
    }

    /// The ID of a screen row.
    pub fn line_id(&self, row: usize) -> LineId {
        self.dropped + (self.start() + row) as LineId
    }

    /// The IDs of every row that still exists.
    pub fn line_ids(&self) -> std::ops::Range<LineId> {
        self.dropped..self.dropped + self.lines.len() as LineId
    }

    /// Finds a row by its ID, unless it has been dropped.
    pub fn line(&self, id: LineId) -> Option<&Row> {
        self.lines.get(usize::try_from(id.checked_sub(self.dropped)?).ok()?)
    }

    /// Changes whenever the rows get new IDs, and old ones lose their meaning.
    pub(crate) fn numbering(&self) -> u64 {
        self.renumbered
    }

    // --- Copying another grid, see `mirror` ---------------------------------

    /// Takes over the size and place of another grid's screen: its top row has
    /// the ID `top`, and its oldest row the ID `first`. With `restart`, all
    /// rows so far are forgotten.
    pub(crate) fn follow(
        &mut self,
        size: (usize, usize),
        first: LineId,
        top: LineId,
        restart: bool,
    ) {
        if restart {
            self.lines.clear();
            self.dropped = top;
        }
        (self.rows, self.cols) = (size.0.max(1), size.1.max(1));
        let excess = first.saturating_sub(self.dropped).min(self.lines.len() as LineId);
        self.lines.drain(..excess as usize);
        // More rows than the copy has may have gone by since the last time.
        self.dropped = self.dropped.max(first);
        let count = top.saturating_sub(self.dropped) as usize + self.rows;
        self.lines.resize_with(count, Row::default);
    }

    /// Finds a row by its ID, to change it.
    pub(crate) fn line_mut(&mut self, id: LineId) -> Option<&mut Row> {
        self.lines.get_mut(usize::try_from(id.checked_sub(self.dropped)?).ok()?)
    }

    /// Adds a row that is older than all others.
    pub(crate) fn push_older(&mut self, row: Row) {
        if let Some(id) = self.dropped.checked_sub(1) {
            self.dropped = id;
            self.lines.push_front(row);
        }
    }

    /// Changes how much scrollback is kept, dropping what is now too much.
    pub fn set_max_scrollback(&mut self, max_scrollback: usize) {
        self.max_scrollback = max_scrollback;
        self.drop_excess();
    }

    /// Forgets the scrollback.
    pub fn clear_scrollback(&mut self) {
        let count = self.scrollback();
        self.lines.drain(..count);
        self.dropped += count as LineId;
    }

    fn drop_excess(&mut self) {
        let excess = self.scrollback().saturating_sub(self.max_scrollback);
        self.lines.drain(..excess);
        self.dropped += excess as LineId;
    }

    /// Moves rows `top..=bottom` up by `count`. New rows at the bottom get the
    /// background `bg`. Rows that leave the top of the *screen* go to the
    /// scrollback, and rows that leave a region further down are lost.
    pub fn scroll_up(&mut self, top: usize, bottom: usize, count: usize, bg: Color) {
        let count = count.min(bottom - top + 1);
        for _ in 0..count {
            if top == 0 && self.max_scrollback > 0 {
                let start = self.start();
                let (history, blank) = retire(&mut self.lines[start], bg);
                self.lines[start] = history;
                // Adding one row moves the start of the screen down by one, so
                // the old top row is scrollback from now on.
                self.lines.insert(start + bottom + 1, blank);
            } else {
                let start = self.start();
                let row = self.lines.remove(start + top);
                self.lines.insert(start + bottom, self.recycled(row, bg));
            }
        }
        self.drop_excess();
    }

    /// Moves rows `top..=bottom` down by `count`, losing rows at the bottom.
    pub fn scroll_down(&mut self, top: usize, bottom: usize, count: usize, bg: Color) {
        let start = self.start();
        for _ in 0..count.min(bottom - top + 1) {
            let row = self.lines.remove(start + bottom);
            self.lines.insert(start + top, self.recycled(row, bg));
        }
    }

    /// Clears a removed row for reuse, which saves an allocation per scroll.
    fn recycled(&self, row: Option<Row>, bg: Color) -> Row {
        let mut row = row.unwrap_or_default();
        row.cells.clear();
        row.cells.resize(self.cols, Cell::blank(bg));
        row.wrapped = false;
        row
    }

    /// Inserts finished rows above screen row `at`, pushing the rest down.
    ///
    /// Empty rows below `cursor` make room first. When there are not enough of
    /// them, the top of the screen moves into the scrollback. Returns where the
    /// cursor's row ended up.
    pub fn insert_rows(&mut self, at: usize, rows: Vec<Row>, cursor: usize) -> usize {
        let count = rows.len();
        let at_index = self.start() + at;
        let cursor_index = self.start() + cursor + count;
        for (i, mut row) in rows.into_iter().enumerate() {
            row.cells.resize(self.cols, Cell::default());
            self.lines.insert(at_index + i, row);
        }
        for _ in 0..count {
            let last_is_empty = self.lines.back().is_some_and(|row| row.used() == 0);
            if !last_is_empty || self.lines.len() - 1 == cursor_index {
                break;
            }
            self.lines.pop_back();
        }
        let cursor = cursor_index.saturating_sub(self.start());
        self.drop_excess();
        cursor
    }

    /// Changes the size and returns the new cursor position.
    ///
    /// With `reflow`, wrapped text is joined and wrapped again at the new
    /// width. The alternate screen does not reflow, because the program on it
    /// redraws everything anyway.
    pub fn resize(&mut self, rows: usize, cols: usize, cursor: Position, reflow: bool) -> Position {
        let (rows, cols) = (rows.max(1), cols.max(1));
        let was_at_bottom = cursor.row + 1 == self.rows;
        // Two places have to be found again afterwards: the cursor, and the
        // top of the screen.
        let mut index = self.start() + cursor.row;
        let mut col = cursor.col;
        let mut top = self.start();

        if cols != self.cols {
            if reflow {
                self.renumbered += 1;
                [(top, _), (index, col)] = self.reflow(cols, [(top, 0), (index, col)]);
            } else {
                for row in &mut self.lines {
                    row.cells.resize(cols, Cell::default());
                }
            }
        }

        // Keep the same text at the top if the cursor still fits below it. A
        // cursor at the bottom stays there instead, so that a taller window
        // shows more scrollback.
        let lowest = (index + 1).saturating_sub(rows);
        let start = if was_at_bottom { lowest } else { top.clamp(lowest, index) };
        // Text below the cursor should stay visible as well.
        let last_used = self.lines.iter().rposition(|row| row.used() > 0).unwrap_or(0);
        let start = start.max((last_used + 1).saturating_sub(rows)).min(index);

        self.lines.resize_with(start + rows, Row::default);
        self.rows = rows;
        self.cols = cols;
        for row in self.lines.iter_mut().skip(start) {
            row.cells.resize(cols, Cell::default());
        }
        self.drop_excess();
        Position { row: index - start, col: col.min(cols - 1) }
    }

    /// Wraps all text again at `cols` columns.
    ///
    /// `places` are positions to keep track of, in order, each as an index into
    /// `lines` and a column. The result says where they are afterwards.
    fn reflow<const N: usize>(
        &mut self,
        cols: usize,
        places: [(usize, usize); N],
    ) -> [(usize, usize); N] {
        let old = std::mem::take(&mut self.lines);
        let last = old.len() - 1;
        let mut moved = places;
        // The logical line being joined, and the places found in it so far.
        let mut text: Vec<Cell> = Vec::new();
        let mut offsets = [None; N];

        for (index, mut row) in old.into_iter().enumerate() {
            for (offset, place) in offsets.iter_mut().zip(places) {
                if place.0 == index {
                    *offset = Some(text.len() + place.1);
                }
            }
            if row.wrapped && index < last {
                row.cells.retain(|cell| !cell.flags.contains(Flags::WRAP_SPACER));
                text.append(&mut row.cells);
                continue;
            }
            row.cells.truncate(row.used());
            text.append(&mut row.cells);
            // More rows in between would tear a picture apart, so its rows are
            // cut off instead.
            // shortcut: the text beside a picture stays cut off when the pane
            // grows again. Keep the hidden cells once that bothers someone.
            if text.first().is_some_and(shows_picture) {
                text.truncate(cols);
                text.pop_if(|cell| cell.flags.contains(Flags::WIDE));
            }

            let first = self.lines.len();
            let breaks = wrap(std::mem::take(&mut text), cols, &mut self.lines);
            for (offset, place) in offsets.iter_mut().zip(&mut moved) {
                if let Some(offset) = offset.take() {
                    // The last break at or before the place starts its row.
                    let row = breaks.iter().rposition(|start| *start <= offset).unwrap_or(0);
                    *place = (first + row, offset - breaks[row]);
                }
            }
        }
        moved
    }
}

/// Splits a screen row in two: its text, in a buffer that is just large enough
/// for the scrollback, and its old full-width buffer, blank and ready for use.
///
/// This runs for every line of output, so it avoids touching the empty tail,
/// which is blank already.
fn retire(row: &mut Row, bg: Color) -> (Row, Row) {
    let used = row.used();
    let mut cells = std::mem::take(&mut row.cells);
    let text = cells[..used].iter_mut().map(std::mem::take).collect();
    if bg != Color::Default {
        cells.fill(Cell::blank(bg));
    }
    (Row { cells: text, wrapped: row.wrapped }, Row { cells, wrapped: false })
}

fn shows_picture(cell: &Cell) -> bool {
    cell.extra.as_ref().is_some_and(|extra| extra.image.is_some())
}

/// Cuts one logical line into rows of at most `cols` cells and appends them to
/// `out`. Returns the offset in `text` at which each new row starts.
fn wrap(mut text: Vec<Cell>, cols: usize, out: &mut VecDeque<Row>) -> Vec<usize> {
    let mut breaks = vec![0];
    let mut offset = 0;
    while text.len() > cols {
        // Never cut a wide character in half.
        let splits_wide = cols > 1 && text[cols].flags.contains(Flags::WIDE_SPACER);
        let end = if splits_wide { cols - 1 } else { cols };
        let rest = text.split_off(end);
        if splits_wide {
            text.push(Cell { flags: Flags::WRAP_SPACER, ..Cell::default() });
        }
        out.push_back(Row { cells: std::mem::replace(&mut text, rest), wrapped: true });
        offset += end;
        breaks.push(offset);
    }
    out.push_back(Row { cells: text, wrapped: false });
    breaks
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(text: &str) -> Row {
        let cells = text.chars().map(|ch| Cell { ch, ..Cell::default() }).collect();
        Row { cells, wrapped: false }
    }

    /// A grid showing `lines`, where a trailing `\` marks a wrapped row.
    fn grid(cols: usize, scrollback: usize, lines: &[&str]) -> Grid {
        let mut grid = Grid::new(lines.len(), cols, scrollback);
        for (i, line) in lines.iter().enumerate() {
            let mut new = row(line.trim_end_matches('\\'));
            new.cells.resize(cols, Cell::default());
            new.wrapped = line.ends_with('\\');
            *grid.row_mut(i) = new;
        }
        grid
    }

    fn text(row: &Row) -> String {
        let mut out = String::new();
        row.cells.iter().for_each(|cell| cell.push_text(&mut out));
        out.trim_end().to_owned()
    }

    fn screen(grid: &Grid) -> Vec<String> {
        (0..grid.rows()).map(|r| text(grid.row(r))).collect()
    }

    fn all(grid: &Grid) -> Vec<String> {
        grid.lines.iter().map(text).collect()
    }

    fn at(row: usize, col: usize) -> Position {
        Position { row, col }
    }

    #[test]
    fn scrolling_the_screen_fills_the_scrollback() {
        let mut g = grid(4, 10, &["a", "b", "c"]);
        g.scroll_up(0, 2, 2, Color::Default);
        assert_eq!(screen(&g), ["c", "", ""]);
        assert_eq!(all(&g), ["a", "b", "c", "", ""]);
    }

    #[test]
    fn a_region_at_the_top_also_fills_the_scrollback() {
        let mut g = grid(6, 10, &["a", "b", "status"]);
        g.scroll_up(0, 1, 1, Color::Default);
        assert_eq!(all(&g), ["a", "b", "", "status"]);
    }

    #[test]
    fn a_region_further_down_does_not() {
        let mut g = grid(4, 10, &["a", "b", "c", "d"]);
        g.scroll_up(1, 2, 1, Color::Default);
        assert_eq!(all(&g), ["a", "c", "", "d"]);
        g.scroll_down(0, 2, 1, Color::Default);
        assert_eq!(all(&g), ["", "a", "c", "d"]);
    }

    #[test]
    fn scrollback_is_limited_and_ids_stay_valid() {
        let mut g = grid(4, 2, &["a", "b"]);
        let b = g.line_id(1);
        g.scroll_up(0, 1, 2, Color::Default);
        g.scroll_up(0, 1, 1, Color::Default);
        assert_eq!(g.scrollback(), 2);
        assert_eq!(g.line(b).map(text), Some("b".into()));
        assert_eq!(g.line(b - 1), None);
    }

    #[test]
    fn scrollback_rows_lose_their_empty_tail() {
        let mut g = grid(100, 5, &["ab", ""]);
        g.scroll_up(0, 1, 1, Color::Default);
        assert_eq!(g.lines[0].cells.len(), 2);
        assert_eq!(g.lines[0].cell(50), &Cell::default());
    }

    #[test]
    fn new_rows_take_the_background_colour() {
        let mut g = grid(2, 0, &["a", "b"]);
        g.scroll_up(0, 1, 1, Color::Indexed(4));
        assert_eq!(g.row(1).cell(0).bg, Color::Indexed(4));
    }

    #[test]
    fn narrowing_wraps_and_widening_joins_again() {
        let mut g = grid(6, 10, &["abcdef", "xy", ""]);
        let cursor = g.resize(3, 4, at(2, 0), true);
        assert_eq!(all(&g), ["abcd", "ef", "xy", ""]);
        assert_eq!(cursor, at(2, 0));
        let cursor = g.resize(3, 6, cursor, true);
        assert_eq!(all(&g), ["abcdef", "xy", ""]);
        assert_eq!(cursor, at(2, 0));
    }

    #[test]
    fn the_cursor_stays_on_its_character() {
        let mut g = grid(8, 10, &["abcdefgh", "", ""]);
        // On the "f", which moves to the second row.
        assert_eq!(g.resize(3, 4, at(0, 5), true), at(1, 1));
        assert_eq!(g.resize(3, 8, at(1, 1), true), at(0, 5));
    }

    #[test]
    fn reflow_never_splits_wide_characters() {
        let mut g = grid(4, 10, &["ab", ""]);
        g.row_mut(0).cells[2] = Cell { ch: '漢', flags: Flags::WIDE, ..Cell::default() };
        g.row_mut(0).cells[3] = Cell { flags: Flags::WIDE_SPACER, ..Cell::default() };
        g.resize(2, 3, at(1, 0), true);
        assert_eq!(all(&g), ["ab", "漢", ""]);
        g.resize(2, 4, at(1, 0), true);
        assert_eq!(all(&g)[0], "ab漢");
        assert_eq!(g.lines[0].used(), 4);
    }

    #[test]
    fn a_picture_stays_in_one_piece() {
        let mut g = grid(6, 10, &["##abcd", "##ef", "$"]);
        for row in 0..2 {
            g.row_mut(row).cells[0].extra_mut().image =
                Some(crate::cell::ImageTile { col: 0, row: row as u16 });
        }
        g.resize(3, 4, at(2, 0), true);
        assert_eq!(all(&g), ["##ab", "##ef", "$"]);
    }

    #[test]
    fn a_taller_window_pulls_text_back_from_the_scrollback() {
        let mut g = grid(4, 10, &["a", "b"]);
        g.scroll_up(0, 1, 1, Color::Default);
        *g.row_mut(1) = row("c   ");
        assert_eq!(g.resize(3, 4, at(1, 1), true), at(2, 1));
        assert_eq!(screen(&g), ["a", "b", "c"]);
    }

    #[test]
    fn a_shorter_window_drops_empty_rows_before_text() {
        let mut g = grid(4, 10, &["a", "b", "", ""]);
        assert_eq!(g.resize(2, 4, at(1, 0), true), at(1, 0));
        assert_eq!(all(&g), ["a", "b"]);
        assert_eq!(g.resize(1, 4, at(1, 0), true), at(0, 0));
        assert_eq!(all(&g), ["a", "b"]);
        assert_eq!(g.scrollback(), 1);
    }

    #[test]
    fn inserted_rows_use_up_empty_space_first() {
        let mut g = grid(4, 10, &["$ ", "", ""]);
        assert_eq!(g.insert_rows(0, vec![row("x"), row("y")], 0), 2);
        assert_eq!(all(&g), ["x", "y", "$"]);
        assert_eq!(g.insert_rows(2, vec![row("z")], 2), 2);
        assert_eq!(all(&g), ["x", "y", "z", "$"]);
        assert_eq!(g.scrollback(), 1);
    }

    #[test]
    fn random_resizes_keep_the_text() {
        let mut g = grid(10, 1000, &["the quick\\", "brown fox", "jumps", "", "over"]);
        let joined = |g: &Grid| all(g).concat().replace(' ', "");
        let before = joined(&g);
        // After the last letter, because text below the cursor may get lost in
        // a window that is too short for it.
        let mut cursor = at(4, 4);
        let mut seed = 7_usize;
        for _ in 0..2000 {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            cursor = g.resize(1 + seed / 7 % 12, 1 + seed / 64 % 30, cursor, true);
            assert!(cursor.row < g.rows() && cursor.col < g.cols());
        }
        assert_eq!(joined(&g), before);
    }
}

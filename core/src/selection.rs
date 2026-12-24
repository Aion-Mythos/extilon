// SPDX-License-Identifier: GPL-3.0-or-later
//! Selecting text with the mouse.

use crate::cell::Flags;
use crate::grid::{Grid, LineId};

/// Characters that belong to a word besides letters and digits. They make a
/// double click select a whole path, URL or option.
const WORD_PUNCTUATION: &str = "_-./~+@%#?&=:";

/// A cell, named so that it can still be found after scrolling.
///
/// The field order matters: comparing two points compares lines first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct Point {
    /// The row.
    pub line: LineId,
    /// The column.
    pub col: usize,
}

/// How much a selection grows with each step of the mouse.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Granularity {
    /// Single characters, after a normal click.
    Character,
    /// Whole words, after a double click.
    Word,
    /// Whole lines, after a triple click.
    Line,
}

/// A range of selected cells. Both ends are included.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    granularity: Granularity,
    anchor: Point,
    start: Point,
    end: Point,
}

impl Selection {
    /// Starts a selection at the cell under the mouse.
    pub fn new(grid: &Grid, at: Point, granularity: Granularity) -> Self {
        let mut selection = Self { granularity, anchor: at, start: at, end: at };
        selection.extend(grid, at);
        selection
    }

    /// Stretches the selection from where it started to `to`.
    pub fn extend(&mut self, grid: &Grid, to: Point) {
        let (first, last) = (self.anchor.min(to), self.anchor.max(to));
        (self.start, self.end) = match self.granularity {
            Granularity::Character => (first, last),
            Granularity::Word => (word_edge(grid, first, false), word_edge(grid, last, true)),
            Granularity::Line => (
                Point { line: logical_start(grid, first.line), col: 0 },
                Point { line: logical_end(grid, last.line), col: usize::MAX },
            ),
        };
    }

    /// Whether the cell is selected.
    pub fn contains(&self, point: Point) -> bool {
        (self.start..=self.end).contains(&point)
    }

    /// The selected text. Lines that were only wrapped to fit the window are
    /// joined again, and spaces at line ends are dropped.
    pub fn text(&self, grid: &Grid) -> String {
        let mut out = String::new();
        for line in self.start.line..=self.end.line {
            let Some(row) = grid.line(line) else { continue };
            let from = if line == self.start.line { self.start.col } else { 0 };
            let to = if line == self.end.line { self.end.col } else { usize::MAX };
            let line_start = out.len();
            for cell in row.cells.iter().take(to.saturating_add(1)).skip(from) {
                cell.push_text(&mut out);
            }
            if !row.wrapped {
                out.truncate(line_start + out[line_start..].trim_end().len());
                if line != self.end.line {
                    out.push('\n');
                }
            }
        }
        out
    }
}

/// First row of the logical line that `line` is part of.
fn logical_start(grid: &Grid, mut line: LineId) -> LineId {
    while line > 0 && grid.line(line - 1).is_some_and(|row| row.wrapped) {
        line -= 1;
    }
    line
}

/// Last row of the logical line that `line` is part of.
fn logical_end(grid: &Grid, mut line: LineId) -> LineId {
    while grid.line(line).is_some_and(|row| row.wrapped) && grid.line(line + 1).is_some() {
        line += 1;
    }
    line
}

/// Walks from `from` to the edge of its word, across wrapped rows.
fn word_edge(grid: &Grid, from: Point, forward: bool) -> Point {
    let is_word = |p: Point| {
        grid.line(p.line).is_some_and(|row| {
            let cell = row.cell(p.col);
            cell.flags.contains(Flags::WIDE_SPACER)
                || cell.flags.contains(Flags::WRAP_SPACER)
                || cell.ch.is_alphanumeric()
                || WORD_PUNCTUATION.contains(cell.ch)
        })
    };
    let step = |p: Point| {
        if forward && p.col + 1 < grid.cols() {
            return Some(Point { col: p.col + 1, ..p });
        }
        if !forward && p.col > 0 {
            return Some(Point { col: p.col - 1, ..p });
        }
        // At the edge of the row, go on only if the text was wrapped there.
        let (line, col) =
            if forward { (p.line + 1, 0) } else { (p.line.checked_sub(1)?, grid.cols() - 1) };
        let continues = grid.line(p.line.min(line))?.wrapped;
        continues.then_some(Point { line, col })
    };
    let mut edge = from;
    while is_word(edge) {
        match step(edge).filter(|next| is_word(*next)) {
            Some(next) => edge = next,
            None => break,
        }
    }
    edge
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terminal::Terminal;

    fn select(term: &Terminal, from: (u64, usize), to: (u64, usize), by: Granularity) -> String {
        let point = |(line, col)| Point { line, col };
        let mut selection = Selection::new(term.grid(), point(from), by);
        selection.extend(term.grid(), point(to));
        selection.text(term.grid())
    }

    fn terminal(text: &str) -> Terminal {
        let mut term = Terminal::new(4, 10, 100);
        term.feed(text.as_bytes());
        term
    }

    #[test]
    fn characters_in_either_direction() {
        let term = terminal("hello\r\nworld");
        assert_eq!(select(&term, (0, 3), (1, 1), Granularity::Character), "lo\nwo");
        assert_eq!(select(&term, (1, 1), (0, 3), Granularity::Character), "lo\nwo");
    }

    #[test]
    fn wrapped_lines_are_joined() {
        let term = terminal("0123456789abc\r\nx");
        assert_eq!(select(&term, (0, 8), (2, 0), Granularity::Character), "89abc\nx");
        assert_eq!(select(&term, (1, 0), (1, 0), Granularity::Line), "0123456789abc");
    }

    #[test]
    fn words_include_paths_and_cross_wraps() {
        let term = terminal("a /usr/share/x b");
        assert_eq!(select(&term, (0, 4), (0, 4), Granularity::Word), "/usr/share/x");
        assert_eq!(select(&term, (0, 1), (0, 1), Granularity::Word), " ");
    }

    #[test]
    fn wide_characters_are_copied_once() {
        let term = terminal("漢字!");
        assert_eq!(select(&term, (0, 0), (0, 9), Granularity::Character), "漢字!");
    }

    #[test]
    fn contains_covers_whole_rows_in_between() {
        let term = terminal("a\r\nb\r\nc");
        let mut selection =
            Selection::new(term.grid(), Point { line: 0, col: 5 }, Granularity::Character);
        selection.extend(term.grid(), Point { line: 2, col: 1 });
        assert!(selection.contains(Point { line: 1, col: 9 }));
        assert!(!selection.contains(Point { line: 0, col: 4 }));
        assert!(!selection.contains(Point { line: 2, col: 2 }));
    }
}

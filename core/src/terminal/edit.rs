// SPDX-License-Identifier: GPL-3.0-or-later
//! Moving the cursor, erasing, inserting and scrolling.

use super::{Screen, Terminal, clear_wide_halves, eraser};
use crate::cell::{Cell, Flags};
use crate::grid::Position;

impl Terminal {
    // --- Cursor -------------------------------------------------------------

    /// Moves to an absolute position. In origin mode, rows count from the top
    /// of the scroll region and the cursor cannot leave it.
    pub(super) fn move_to(&mut self, row: usize, col: usize) {
        let origin = self.modes.origin;
        let last_col = self.cols() - 1;
        let screen = self.screen_mut();
        let row = if origin {
            (screen.top + row).min(screen.bottom)
        } else {
            row.min(screen.grid.rows() - 1)
        };
        screen.cursor.at = Position { row, col: col.min(last_col) };
        screen.cursor.pending_wrap = false;
    }

    /// Moves to a column of the current row.
    pub(super) fn move_to_col(&mut self, col: usize) {
        let last_col = self.cols() - 1;
        let cursor = &mut self.screen_mut().cursor;
        cursor.at.col = col.min(last_col);
        cursor.pending_wrap = false;
    }

    /// Moves to a row, keeping the column.
    pub(super) fn move_to_row(&mut self, row: usize) {
        self.move_to(row, self.cursor().col);
    }

    /// Moves up. The top of the scroll region stops the cursor, unless it was
    /// already above it.
    pub(super) fn move_up(&mut self, count: usize) {
        let Screen { cursor, top, .. } = self.screen_mut();
        let limit = if cursor.at.row >= *top { *top } else { 0 };
        cursor.at.row = cursor.at.row.saturating_sub(count).max(limit);
        cursor.pending_wrap = false;
    }

    /// Moves down, with the same rule for the bottom of the region.
    pub(super) fn move_down(&mut self, count: usize) {
        let Screen { grid, cursor, bottom, .. } = self.screen_mut();
        let limit = if cursor.at.row <= *bottom { *bottom } else { grid.rows() - 1 };
        cursor.at.row = (cursor.at.row + count).min(limit);
        cursor.pending_wrap = false;
    }

    pub(super) fn move_left(&mut self, count: usize) {
        self.move_to_col(self.cursor().col.saturating_sub(count));
    }

    pub(super) fn move_right(&mut self, count: usize) {
        self.move_to_col(self.cursor().col + count);
    }

    /// Moves down one row, scrolling at the bottom of the region.
    pub(super) fn line_feed(&mut self) {
        let Screen { grid, cursor, top, bottom, .. } = self.screen_mut();
        cursor.pending_wrap = false;
        if cursor.at.row == *bottom {
            grid.scroll_up(*top, *bottom, 1, eraser(cursor));
        } else if cursor.at.row + 1 < grid.rows() {
            cursor.at.row += 1;
        }
    }

    /// Moves up one row, scrolling at the top of the region.
    pub(super) fn reverse_line_feed(&mut self) {
        let Screen { grid, cursor, top, bottom, .. } = self.screen_mut();
        cursor.pending_wrap = false;
        if cursor.at.row == *top {
            grid.scroll_down(*top, *bottom, 1, eraser(cursor));
        } else {
            cursor.at.row = cursor.at.row.saturating_sub(1);
        }
    }

    // --- Tabs ---------------------------------------------------------------

    pub(super) fn tab_forward(&mut self, count: usize) {
        for _ in 0..count.min(self.cols()) {
            let from = self.cursor().col + 1;
            let next = (from..self.cols()).find(|col| self.tab_stops[*col]);
            self.move_to_col(next.unwrap_or(self.cols() - 1));
        }
    }

    pub(super) fn tab_backward(&mut self, count: usize) {
        for _ in 0..count.min(self.cols()) {
            let previous = (0..self.cursor().col).rfind(|col| self.tab_stops[*col]);
            self.move_to_col(previous.unwrap_or(0));
        }
    }

    // --- Erasing ------------------------------------------------------------

    /// Clears cells `from..to` of a row.
    fn erase_cells(&mut self, row: usize, from: usize, to: usize) {
        let Screen { grid, cursor, .. } = self.screen_mut();
        let to = to.min(grid.cols());
        if from >= to {
            return;
        }
        let row = grid.row_mut(row);
        clear_wide_halves(&mut row.cells, from, to);
        row.cells[from..to].fill(Cell::blank(eraser(cursor)));
        if to == row.cells.len() {
            row.wrapped = false;
        }
    }

    /// Clears rows `from..to`.
    pub(super) fn erase_rows(&mut self, from: usize, to: usize) {
        for row in from..to {
            self.erase_cells(row, 0, self.cols());
        }
    }

    /// `CSI J`: part of the screen.
    pub(super) fn erase_display(&mut self, part: u16) {
        let Position { row, col } = self.cursor();
        match part {
            0 => {
                self.erase_cells(row, col, self.cols());
                self.erase_rows(row + 1, self.rows());
            }
            1 => {
                self.erase_rows(0, row);
                self.erase_cells(row, 0, col + 1);
            }
            2 => {
                self.keep_screen_in_scrollback();
                self.erase_rows(0, self.rows());
            }
            3 => {
                self.screen_mut().grid.clear_scrollback();
                self.view_top = None;
            }
            _ => return,
        }
        self.screen_mut().cursor.pending_wrap = false;
        self.selection = None;
    }

    /// Clearing the whole screen, as Ctrl+L does, scrolls the text away
    /// instead of destroying it. Kitty and Ghostty work this way too.
    fn keep_screen_in_scrollback(&mut self) {
        if self.on_alternate {
            return;
        }
        let Screen { grid, cursor, .. } = &mut self.primary;
        let used = (0..grid.rows()).rfind(|row| grid.row(*row).used() > 0);
        if let Some(last) = used {
            grid.scroll_up(0, grid.rows() - 1, last + 1, eraser(cursor));
        }
    }

    /// `CSI K`: part of the row.
    pub(super) fn erase_line(&mut self, part: u16) {
        let Position { row, col } = self.cursor();
        match part {
            0 => self.erase_cells(row, col, self.cols()),
            1 => self.erase_cells(row, 0, col + 1),
            2 => self.erase_cells(row, 0, self.cols()),
            _ => return,
        }
        self.screen_mut().cursor.pending_wrap = false;
    }

    /// `CSI X`: clears cells from the cursor on, without moving anything.
    pub(super) fn erase_chars(&mut self, count: usize) {
        let Position { row, col } = self.cursor();
        self.erase_cells(row, col, col + count);
        self.screen_mut().cursor.pending_wrap = false;
    }

    // --- Inserting and deleting ---------------------------------------------

    /// `CSI @`: makes room at the cursor, pushing cells off the right edge.
    pub(super) fn insert_blank(&mut self, count: usize) {
        let Screen { grid, cursor, .. } = self.screen_mut();
        let col = cursor.at.col;
        let row = &mut grid.row_mut(cursor.at.row).cells;
        let count = count.min(row.len() - col);
        clear_wide_halves(row, col, col);
        row[col..].rotate_right(count);
        row[col..col + count].fill(Cell::blank(eraser(cursor)));
        // A wide character may have lost its right half over the edge.
        if let Some(last) = row.last_mut().filter(|cell| cell.flags.contains(Flags::WIDE)) {
            *last = Cell::blank(last.bg);
        }
        cursor.pending_wrap = false;
    }

    /// `CSI P`: removes cells at the cursor and pulls the rest to the left.
    pub(super) fn delete_chars(&mut self, count: usize) {
        let Screen { grid, cursor, .. } = self.screen_mut();
        let col = cursor.at.col;
        let row = &mut grid.row_mut(cursor.at.row).cells;
        let count = count.min(row.len() - col);
        clear_wide_halves(row, col, col + count);
        row[col..].rotate_left(count);
        let end = row.len();
        row[end - count..].fill(Cell::blank(eraser(cursor)));
        cursor.pending_wrap = false;
    }

    /// `CSI L`: inserts rows at the cursor, inside the scroll region.
    pub(super) fn insert_lines(&mut self, count: usize) {
        let Screen { grid, cursor, top, bottom, .. } = self.screen_mut();
        if (*top..=*bottom).contains(&cursor.at.row) {
            grid.scroll_down(cursor.at.row, *bottom, count, eraser(cursor));
            self.move_to_col(0);
        }
    }

    /// `CSI M`: deletes rows at the cursor, inside the scroll region.
    pub(super) fn delete_lines(&mut self, count: usize) {
        let Screen { grid, cursor, top, bottom, .. } = self.screen_mut();
        if (*top..=*bottom).contains(&cursor.at.row) {
            grid.scroll_up(cursor.at.row, *bottom, count, eraser(cursor));
            self.move_to_col(0);
        }
    }

    // --- Scroll region ------------------------------------------------------

    /// `CSI S`.
    pub(super) fn scroll_region_up(&mut self, count: usize) {
        let Screen { grid, cursor, top, bottom, .. } = self.screen_mut();
        grid.scroll_up(*top, *bottom, count, eraser(cursor));
    }

    /// `CSI T`.
    pub(super) fn scroll_region_down(&mut self, count: usize) {
        let Screen { grid, cursor, top, bottom, .. } = self.screen_mut();
        grid.scroll_down(*top, *bottom, count, eraser(cursor));
    }

    /// `CSI r`, with rows counted from 1. An invalid region is ignored.
    pub(super) fn set_margins(&mut self, top: usize, bottom: usize) {
        let rows = self.rows();
        let bottom = if bottom == 0 { rows } else { bottom.min(rows) };
        let top = top.max(1);
        if top < bottom {
            let screen = self.screen_mut();
            (screen.top, screen.bottom) = (top - 1, bottom - 1);
            self.move_to(0, 0);
        }
    }

    pub(super) fn reset_margins(&mut self) {
        let screen = self.screen_mut();
        (screen.top, screen.bottom) = (0, screen.grid.rows() - 1);
    }

    /// `ESC # 8`: fills the screen with E, to align the picture tube. vttest
    /// draws its borders on top of this.
    pub(super) fn alignment_test(&mut self) {
        self.reset_margins();
        self.modes.origin = false;
        self.move_to(0, 0);
        for row in 0..self.rows() {
            let row = self.screen_mut().grid.row_mut(row);
            row.cells.fill(Cell { ch: 'E', ..Cell::default() });
            row.wrapped = false;
        }
    }
}

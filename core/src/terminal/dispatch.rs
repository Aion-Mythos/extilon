// SPDX-License-Identifier: GPL-3.0-or-later
//! Which sequence calls which method. This is the list of everything that
//! Extilon understands.

use super::{CursorShape, CursorStyle, Event, Terminal, sgr};
use crate::parser::{Handler, Params};

/// A VT220 with colour. Programs use this to decide what they may send.
const PRIMARY_ATTRIBUTES: &str = "\x1b[?62;4;22c";
/// Limit for the stacks that programs push to and may forget to pop.
const MAX_STACK: usize = 16;

impl Handler for Terminal {
    fn print(&mut self, text: &str) {
        let mut rest = text;
        while !rest.is_empty() {
            let ascii = rest.bytes().position(|b| !b.is_ascii()).unwrap_or(rest.len());
            let done = self.print_ascii(&rest.as_bytes()[..ascii]);
            rest = &rest[done..];
            // Whatever the fast path did not take goes one at a time.
            if let Some(ch) = rest.chars().next().filter(|_| done == 0) {
                self.print_char(ch);
                rest = &rest[ch.len_utf8()..];
            }
        }
    }

    fn execute(&mut self, control: u8) {
        match control {
            0x07 => self.events.push(Event::Bell),
            0x08 => self.move_left(1),
            0x09 => self.tab_forward(1),
            // Vertical tab and form feed act like line feed.
            0x0a..=0x0c => {
                self.line_feed();
                if self.modes.newline {
                    self.move_to_col(0);
                }
            }
            0x0d => self.move_to_col(0),
            0x0e => self.screen_mut().cursor.charsets.activate(1),
            0x0f => self.screen_mut().cursor.charsets.activate(0),
            _ => {}
        }
    }

    fn esc(&mut self, intermediates: &[u8], last: u8) {
        match (intermediates, last) {
            (b"", b'7') => self.save_cursor(),
            (b"", b'8') => self.restore_cursor(),
            (b"", b'D') => self.line_feed(),
            (b"", b'E') => {
                self.line_feed();
                self.move_to_col(0);
            }
            (b"", b'H') => {
                let col = self.cursor().col;
                self.tab_stops[col] = true;
            }
            (b"", b'M') => self.reverse_line_feed(),
            (b"", b'N') => self.screen_mut().cursor.charsets.shift_once(2),
            (b"", b'O') => self.screen_mut().cursor.charsets.shift_once(3),
            (b"", b'Z') => self.reply(PRIMARY_ATTRIBUTES),
            (b"", b'c') => self.full_reset(),
            (b"", b'n') => self.screen_mut().cursor.charsets.activate(2),
            (b"", b'o') => self.screen_mut().cursor.charsets.activate(3),
            (b"(", name) => self.screen_mut().cursor.charsets.load(0, name),
            (b")", name) => self.screen_mut().cursor.charsets.load(1, name),
            (b"*", name) => self.screen_mut().cursor.charsets.load(2, name),
            (b"+", name) => self.screen_mut().cursor.charsets.load(3, name),
            (b"#", b'8') => self.alignment_test(),
            _ => {}
        }
    }

    fn csi(&mut self, params: &Params, intermediates: &[u8], last: u8) {
        let count = params.count(0);
        match (intermediates, last) {
            // Cursor movement
            (b"", b'A') => self.move_up(count),
            (b"", b'B' | b'e') => self.move_down(count),
            (b"", b'C' | b'a') => self.move_right(count),
            (b"", b'D') => self.move_left(count),
            (b"", b'E') => {
                self.move_down(count);
                self.move_to_col(0);
            }
            (b"", b'F') => {
                self.move_up(count);
                self.move_to_col(0);
            }
            (b"", b'G' | b'`') => self.move_to_col(count - 1),
            (b"", b'H' | b'f') => self.move_to(count - 1, params.count(1) - 1),
            (b"", b'd') => self.move_to_row(count - 1),
            (b"", b'I') => self.tab_forward(count),
            (b"", b'Z') => self.tab_backward(count),
            (b"", b's') => self.save_cursor(),
            (b"", b'u') => self.restore_cursor(),

            // Erasing and editing
            (b"" | b"?", b'J') => self.erase_display(params.get(0)),
            (b"" | b"?", b'K') => self.erase_line(params.get(0)),
            (b"", b'X') => self.erase_chars(count),
            (b"", b'@') => self.insert_blank(count),
            (b"", b'P') => self.delete_chars(count),
            (b"", b'L') => self.insert_lines(count),
            (b"", b'M') => self.delete_lines(count),
            (b"", b'S') => self.scroll_region_up(count),
            (b"", b'T') if params.len() <= 1 => self.scroll_region_down(count),
            (b"", b'b') => self.repeat(count),

            // Settings
            (b"", b'm') => sgr::apply(&mut self.screen_mut().cursor.pen, params),
            (b"", b'r') => self.set_margins(params.get(0).into(), params.get(1).into()),
            (b"", b'g') => self.clear_tab_stops(params.get(0)),
            (b"", b'h' | b'l') => {
                params.groups().for_each(|mode| self.set_ansi_mode(mode[0], last == b'h'));
            }
            (b"?", b'h' | b'l') => {
                params.groups().for_each(|mode| self.set_private_mode(mode[0], last == b'h'));
            }
            (b" ", b'q') => self.set_cursor_style(params.get(0)),
            (b"!", b'p') => self.soft_reset(),

            // Questions
            (b"", b'c') => self.reply(PRIMARY_ATTRIBUTES),
            (b">", b'c') => self.reply("\x1b[>1;1;0c"),
            (b"" | b"?", b'n') => self.report_status(params.get(0), intermediates),
            (b"$", b'p') => self.report_ansi_mode(params.get(0)),
            (b"?$", b'p') => self.report_private_mode(params.get(0)),
            (b">", b'q') => {
                self.reply(concat!("\x1bP>|extilon ", env!("CARGO_PKG_VERSION"), "\x1b\\"));
            }
            (b"", b't') => self.window_operation(params),

            // Kitty keyboard protocol
            (b"?", b'u') => {
                let flags = self.key_modes().kitty;
                self.reply(&format!("\x1b[?{flags}u"));
            }
            (b">", b'u') => self.push_keyboard(params.get(0)),
            (b"<", b'u') => {
                let stack = &mut self.screen_mut().keyboard;
                stack.truncate(stack.len().saturating_sub(count));
            }
            (b"=", b'u') => self.change_keyboard(params.get(0), params.count(1)),
            _ => {}
        }
    }

    fn osc(&mut self, data: &[u8], terminator: &'static str) {
        self.dispatch_osc(data, terminator);
    }

    fn dcs(&mut self, _params: &Params, intermediates: &[u8], last: u8, data: &[u8]) {
        match (intermediates, last) {
            (b"$", b'q') => self.report_setting(data),
            (b"+", b'q') => self.report_capabilities(data),
            (b"", b'q') => self.sixel(data),
            _ => {}
        }
    }

    fn apc(&mut self, data: &[u8]) {
        if let Some(command) = data.strip_prefix(b"G") {
            self.kitty_graphics(command);
        }
    }
}

impl Terminal {
    /// `CSI b`: prints the last character again.
    fn repeat(&mut self, count: usize) {
        let Some(ch) = self.last_char else { return };
        // More than one screen full cannot make a visible difference.
        for _ in 0..count.min(self.rows() * self.cols()) {
            self.print_char(ch);
        }
    }

    fn clear_tab_stops(&mut self, which: u16) {
        let col = self.cursor().col;
        match which {
            0 => self.tab_stops[col] = false,
            3 => self.tab_stops.fill(false),
            _ => {}
        }
    }

    /// `CSI n SP q`: odd numbers blink, 0 is the user's own choice.
    fn set_cursor_style(&mut self, style: u16) {
        let shape = match style {
            1 | 2 => CursorShape::Block,
            3 | 4 => CursorShape::Underline,
            5 | 6 => CursorShape::Bar,
            _ => {
                self.cursor_style = None;
                return;
            }
        };
        self.cursor_style = Some(CursorStyle { shape, blink: style % 2 == 1 });
    }

    fn report_status(&mut self, question: u16, marker: &[u8]) {
        let marker = if marker.is_empty() { "" } else { "?" };
        match question {
            5 if marker.is_empty() => self.reply("\x1b[0n"),
            6 => {
                let at = self.cursor();
                let top = if self.modes.origin { self.screen().top } else { 0 };
                let (row, col) = (at.row.saturating_sub(top) + 1, at.col + 1);
                self.reply(&format!("\x1b[{marker}{row};{col}R"));
            }
            _ => {}
        }
    }

    /// `CSI t`: only the harmless operations. Programs may ask for sizes and
    /// save the title, but not move or resize the window.
    fn window_operation(&mut self, params: &Params) {
        let (rows, cols) = (self.rows(), self.cols());
        let (width, height) = (usize::from(self.cell_size.0), usize::from(self.cell_size.1));
        match params.get(0) {
            14 => self.reply(&format!("\x1b[4;{};{}t", rows * height, cols * width)),
            16 => self.reply(&format!("\x1b[6;{height};{width}t")),
            18 => self.reply(&format!("\x1b[8;{rows};{cols}t")),
            22 if self.title_stack.len() < MAX_STACK => self.title_stack.push(self.title.clone()),
            23 => {
                if let Some(title) = self.title_stack.pop() {
                    self.title.clone_from(&title);
                    self.events.push(Event::Title(title));
                }
            }
            _ => {}
        }
    }

    fn push_keyboard(&mut self, flags: u16) {
        let stack = &mut self.screen_mut().keyboard;
        if stack.len() == MAX_STACK {
            stack.remove(0);
        }
        stack.push((flags & 0x1f) as u8);
    }

    /// `CSI = flags ; how u`: 1 replaces, 2 adds and 3 removes flags.
    fn change_keyboard(&mut self, flags: u16, how: usize) {
        let flags = (flags & 0x1f) as u8;
        let stack = &mut self.screen_mut().keyboard;
        if stack.is_empty() {
            stack.push(0);
        }
        if let Some(current) = stack.last_mut() {
            *current = match how {
                1 => flags,
                2 => *current | flags,
                3 => *current & !flags,
                _ => return,
            };
        }
    }

    /// `DCS $ q`: reports a setting in the form that would set it again.
    fn report_setting(&mut self, name: &[u8]) {
        let screen = self.screen();
        let value = match name {
            b"m" => format!("{}m", sgr::describe(&screen.cursor.pen)),
            b"r" => format!("{};{}r", screen.top + 1, screen.bottom + 1),
            b" q" => {
                let style = self.cursor_style();
                let shape = match style.shape {
                    CursorShape::Block => 1,
                    CursorShape::Underline => 3,
                    CursorShape::Bar => 5,
                };
                format!("{} q", shape + u8::from(!style.blink))
            }
            _ => {
                self.reply("\x1bP0$r\x1b\\");
                return;
            }
        };
        self.reply(&format!("\x1bP1$r{value}\x1b\\"));
    }

    /// `DCS + q`: terminfo entries by name. Names and values are in hex.
    fn report_capabilities(&mut self, names: &[u8]) {
        let hex = |text: &str| text.bytes().map(|b| format!("{b:02x}")).collect::<String>();
        for name in String::from_utf8_lossy(names).split(';') {
            let known = [("TN", "xterm-256color"), ("Co", "256"), ("RGB", "8")];
            let found = known.iter().find(|(known, _)| hex(known).eq_ignore_ascii_case(name));
            let reply = match found {
                Some((_, value)) => format!("\x1bP1+r{name}={}\x1b\\", hex(value)),
                None => "\x1bP0+r\x1b\\".to_owned(),
            };
            self.reply(&reply);
        }
    }
}

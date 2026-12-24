// SPDX-License-Identifier: GPL-3.0-or-later
//! `TerminalView`, the QML element that shows one session.
//!
//! It draws through its base class `GridItem`, and passes keys, mouse events
//! and sizes from QML on to the session.

use std::pin::Pin;
use std::sync::Mutex;

use cxx_qt::casting::Upcast;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::QString;
use extilon_core::input::{
    KeyKind, Mods, MouseButton, MouseEvent, MouseKind, encode_key, encode_mouse, encode_paste,
};
use extilon_core::selection::Granularity;
use extilon_core::terminal::{Event, MouseMode};
use extilon_render::{GridItem, Painter};

use crate::session::Session;
use crate::{desktop, keymap};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("grid_item.h");
        type GridItem = extilon_render::GridItem;
    }

    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = GridItem]
        #[qproperty(QString, title)]
        #[qproperty(bool, focused, READ, WRITE = set_focused, NOTIFY)]
        #[qproperty(bool, cursor_blinks, cxx_name = "cursorBlinks")]
        type TerminalView = super::TerminalViewRust;

        /// Starts the shell. `beside` is the tab whose directory to start in.
        #[qinvokable]
        fn start(self: Pin<&mut Self>);

        /// Fits the grid to the item, which has `scale` physical pixels per
        /// logical one.
        #[qinvokable]
        fn relayout(self: Pin<&mut Self>, width: f64, height: f64, scale: f64);

        /// The shell and everything it started have ended.
        #[qsignal]
        fn exited(self: Pin<&mut Self>);

        #[qsignal]
        fn bell(self: Pin<&mut Self>);

        #[qinvokable]
        #[cxx_name = "setFocused"]
        fn set_focused(self: Pin<&mut Self>, focused: bool);

        #[qinvokable]
        #[cxx_name = "setCursorOn"]
        fn set_cursor_on(self: Pin<&mut Self>, on: bool);

        /// Handles a key. `kind` is 1 for a press, 2 for a repeat and 3 for a
        /// release.
        #[qinvokable]
        fn key(self: Pin<&mut Self>, key: i32, modifiers: i32, text: &QString, kind: i32);

        /// Text from an input method, called by the base class.
        #[cxx_override]
        fn composed(self: Pin<&mut Self>, commit: &QString, preedit: &QString);

        /// Handles a mouse button, at a position in the item. `clicks` counts
        /// quick repeated clicks. Returns true if a program took the event.
        #[qinvokable]
        #[cxx_name = "mousePress"]
        fn mouse_press(
            self: Pin<&mut Self>,
            x: f64,
            y: f64,
            button: i32,
            modifiers: i32,
            clicks: i32,
        );

        #[qinvokable]
        #[cxx_name = "mouseMove"]
        fn mouse_move(self: Pin<&mut Self>, x: f64, y: f64, buttons: i32, modifiers: i32);

        #[qinvokable]
        #[cxx_name = "mouseRelease"]
        fn mouse_release(self: Pin<&mut Self>, x: f64, y: f64, button: i32, modifiers: i32);

        /// Handles the wheel, with angles in Qt's unit of 1/8 degree.
        #[qinvokable]
        fn wheel(self: Pin<&mut Self>, x: f64, y: f64, dx: i32, dy: i32, modifiers: i32);

        /// Scrolls by a number of pages. Positive numbers go back in time.
        #[qinvokable]
        #[cxx_name = "scrollPages"]
        fn scroll_pages(self: Pin<&mut Self>, pages: i32);

        #[qinvokable]
        fn copy(self: Pin<&mut Self>);

        #[qinvokable]
        fn paste(self: Pin<&mut Self>, primary: bool);
    }

    impl cxx_qt::Threading for TerminalView {}
}

/// One notch of a mouse wheel in Qt's unit.
const WHEEL_NOTCH: i32 = 120;
/// Rows that one notch scrolls.
const WHEEL_ROWS: i32 = 3;
const LEFT: i32 = 1;
const RIGHT: i32 = 2;
const MIDDLE: i32 = 4;

/// The first shell, started by `main` while Qt is still loading. The first
/// view picks it up.
static FIRST_SESSION: Mutex<Option<Session>> = Mutex::new(None);

/// Hands over the shell for the first tab.
pub(crate) fn set_first_session(session: Session) {
    if let Ok(mut slot) = FIRST_SESSION.lock() {
        *slot = Some(session);
    }
}

/// State of a [`ffi::TerminalView`].
#[derive(Default)]
pub struct TerminalViewRust {
    title: QString,
    focused: bool,
    cursor_blinks: bool,
    session: Option<Session>,
    /// Size of a cell in logical pixels, to find the cell under the mouse.
    cell: (f64, f64),
    /// Wheel movement that did not add up to a whole row yet.
    wheel_rest: (i32, i32),
    /// Where the left button went down, and how often it was clicked. The
    /// selection starts only when the mouse leaves that cell.
    pressed: Option<(usize, usize)>,
    selecting: bool,
}

impl ffi::TerminalView {
    fn painter(self: Pin<&mut Self>) -> &mut Painter {
        let item: Pin<&mut GridItem> = self.upcast_pin();
        item.painter()
    }

    /// Asks Qt to draw a new frame.
    fn redraw(self: Pin<&mut Self>) {
        let item: Pin<&mut GridItem> = self.upcast_pin();
        item.request_frame();
    }

    fn start(mut self: Pin<&mut Self>) {
        let first = FIRST_SESSION.lock().ok().and_then(|mut slot| slot.take());
        let session = first.map_or_else(|| Session::start(None, 10_000), Ok);
        let session = match session {
            Ok(session) => session,
            Err(error) => {
                eprintln!("extilon: cannot start the shell: {error}");
                self.exited();
                return;
            }
        };
        let thread = self.qt_thread();
        session.set_waker(move || {
            // Fails only while the window is closing.
            let _ = thread.queue(Self::on_output);
        });
        self.as_mut().painter().set_terminal(session.shared_terminal());
        self.as_mut().rust_mut().session = Some(session);
    }

    /// Runs on the GUI thread after the session rang.
    fn on_output(mut self: Pin<&mut Self>) {
        let Some(session) = &self.session else { return };
        let events = session.answer();
        let ended = session.has_exited();
        let blinks = session.terminal().cursor_style().blink;
        for event in events {
            match event {
                Event::Title(title) => self.as_mut().set_title(QString::from(&title)),
                Event::Copy(text) => desktop::set_clipboard(&QString::from(&text), false),
                Event::Bell => self.as_mut().bell(),
            }
        }
        self.as_mut().set_cursor_blinks(blinks);
        self.as_mut().redraw();
        if ended {
            self.exited();
        }
    }

    fn relayout(mut self: Pin<&mut Self>, width: f64, height: f64, scale: f64) {
        // Points are 1/72 inch, and Wayland defines an inch as 96 pixels.
        let size_px = (11.0 * 96.0 / 72.0 * scale).round() as u32;
        let metrics = self.as_mut().painter().set_font("JetBrains Mono NL", size_px);
        let cell = (f64::from(metrics.cell_width) / scale, f64::from(metrics.cell_height) / scale);
        if cell.0 <= 0.0 || width <= 0.0 || height <= 0.0 {
            return;
        }
        let padding = f64::from(self.as_mut().painter().view().padding);
        let count =
            |size: f64, cell: f64| ((size - 2.0 * padding) / cell).floor().max(1.0) as usize;
        let (rows, cols) = (count(height, cell.1), count(width, cell.0));
        let mut rust = self.as_mut().rust_mut();
        rust.cell = cell;
        if let Some(session) = &mut rust.session {
            session.resize(rows, cols, (metrics.cell_width, metrics.cell_height));
        }
        self.redraw();
    }

    // --- Focus and cursor -----------------------------------------------------

    fn set_focused(mut self: Pin<&mut Self>, focused: bool) {
        if self.focused == focused {
            return;
        }
        self.as_mut().rust_mut().focused = focused;
        self.as_mut().focused_changed();
        if let Some(session) = &self.session
            && session.terminal().modes().focus
        {
            session.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
        }
        let painter = self.as_mut().painter();
        let mut view = painter.view().clone();
        (view.focused, view.cursor_on) = (focused, true);
        painter.set_view(view);
        self.redraw();
    }

    fn set_cursor_on(mut self: Pin<&mut Self>, on: bool) {
        let painter = self.as_mut().painter();
        if painter.view().cursor_on != on {
            let mut view = painter.view().clone();
            view.cursor_on = on;
            painter.set_view(view);
            self.redraw();
        }
    }

    // --- Keyboard -------------------------------------------------------------

    fn key(self: Pin<&mut Self>, key: i32, modifiers: i32, text: &QString, kind: i32) {
        let kind = match kind {
            2 => KeyKind::Repeat,
            3 => KeyKind::Release,
            _ => KeyKind::Press,
        };
        let Some(event) = keymap::event(key, modifiers, text.to_string(), kind) else { return };
        let Some(session) = &self.session else { return };
        let modes = session.terminal().key_modes();
        self.send_input(encode_key(&event, modes));
    }

    fn composed(mut self: Pin<&mut Self>, commit: &QString, preedit: &QString) {
        self.as_mut().send_input(commit.to_string().into_bytes());
        let painter = self.as_mut().painter();
        let mut view = painter.view().clone();
        view.preedit = preedit.to_string();
        painter.set_view(view);
        self.redraw();
    }

    /// Sends something the user typed, which also ends looking at the past.
    fn send_input(self: Pin<&mut Self>, bytes: Vec<u8>) {
        let Some(session) = self.session.as_ref().filter(|_| !bytes.is_empty()) else { return };
        let moved = {
            let mut terminal = session.terminal();
            let moved = terminal.view_offset() > 0 || terminal.selection().is_some();
            terminal.scroll_to_bottom();
            terminal.clear_selection();
            moved
        };
        session.write(bytes);
        if moved {
            self.redraw();
        }
    }

    // --- Mouse ----------------------------------------------------------------

    /// The cell at a position in the item, limited to the grid.
    fn cell_at(mut self: Pin<&mut Self>, x: f64, y: f64) -> (usize, usize) {
        let padding = f64::from(self.as_mut().painter().view().padding);
        let index =
            |pos: f64, cell: f64| ((pos - padding) / cell.max(1.0)).floor().max(0.0) as usize;
        let (row, col) = (index(y, self.cell.1), index(x, self.cell.0));
        let Some(session) = &self.session else { return (0, 0) };
        let terminal = session.terminal();
        (row.min(terminal.rows() - 1), col.min(terminal.cols() - 1))
    }

    /// Offers a mouse event to the program. Returns false if the program does
    /// not use the mouse, or if Shift is held to select text regardless.
    fn report_mouse(
        self: Pin<&mut Self>,
        kind: MouseKind,
        button: MouseButton,
        (row, col): (usize, usize),
        mods: Mods,
    ) -> bool {
        let Some(session) = &self.session else { return false };
        let modes = session.terminal().modes().clone();
        if modes.mouse == MouseMode::Off || mods.contains(Mods::SHIFT) {
            return false;
        }
        session.write(encode_mouse(MouseEvent { kind, button, mods, row, col }, &modes));
        true
    }

    fn mouse_press(
        mut self: Pin<&mut Self>,
        x: f64,
        y: f64,
        button: i32,
        modifiers: i32,
        clicks: i32,
    ) {
        let at = self.as_mut().cell_at(x, y);
        let mods = keymap::mods(modifiers);
        if self.as_mut().report_mouse(MouseKind::Press, qt_button(button), at, mods) {
            return;
        }
        match button {
            LEFT => self.start_selecting(at, clicks),
            MIDDLE => self.paste(true),
            _ => {}
        }
    }

    fn start_selecting(mut self: Pin<&mut Self>, at: (usize, usize), clicks: i32) {
        let granularity = match clicks {
            2 => Some(Granularity::Word),
            3 => Some(Granularity::Line),
            _ => None,
        };
        if let Some(session) = &self.session {
            let mut terminal = session.terminal();
            terminal.clear_selection();
            if let Some(granularity) = granularity {
                terminal.start_selection(at.0, at.1, granularity);
            }
        }
        let mut rust = self.as_mut().rust_mut();
        rust.pressed = Some(at);
        rust.selecting = granularity.is_some();
        self.redraw();
    }

    fn mouse_move(mut self: Pin<&mut Self>, x: f64, y: f64, buttons: i32, modifiers: i32) {
        let at = self.as_mut().cell_at(x, y);
        let held = [LEFT, MIDDLE, RIGHT].into_iter().find(|button| buttons & button != 0);
        let button = held.map_or(MouseButton::None, qt_button);
        let Some(origin) = self.pressed else {
            self.report_mouse(MouseKind::Move, button, at, keymap::mods(modifiers));
            return;
        };
        if at == origin && !self.selecting {
            return;
        }
        if let Some(session) = &self.session {
            let mut terminal = session.terminal();
            if !self.selecting {
                terminal.start_selection(origin.0, origin.1, Granularity::Character);
            }
            // Dragging past the edge scrolls.
            let height = self.cell.1 * terminal.rows() as f64;
            if y < 0.0 {
                terminal.scroll_view(1);
            } else if y > height {
                terminal.scroll_view(-1);
            }
            terminal.extend_selection(at.0, at.1);
        }
        self.as_mut().rust_mut().selecting = true;
        self.redraw();
    }

    fn mouse_release(mut self: Pin<&mut Self>, x: f64, y: f64, button: i32, modifiers: i32) {
        if self.pressed.is_none() || button != LEFT {
            let at = self.as_mut().cell_at(x, y);
            self.report_mouse(MouseKind::Release, qt_button(button), at, keymap::mods(modifiers));
            return;
        }
        let mut rust = self.as_mut().rust_mut();
        rust.pressed = None;
        rust.selecting = false;
        // Selected text can be pasted with the middle button right away.
        let text = self.session.as_ref().and_then(|session| session.terminal().selected_text());
        if let Some(text) = text {
            desktop::set_clipboard(&QString::from(&text), true);
        }
    }

    fn wheel(mut self: Pin<&mut Self>, x: f64, y: f64, dx: i32, dy: i32, modifiers: i32) {
        let at = self.as_mut().cell_at(x, y);
        let mods = keymap::mods(modifiers);
        let mut rust = self.as_mut().rust_mut();
        // Touchpads send many small steps, so what is left over is kept.
        let unit = WHEEL_NOTCH / WHEEL_ROWS;
        rust.wheel_rest.0 += dx;
        rust.wheel_rest.1 += dy;
        let (cols, rows) = (rust.wheel_rest.0 / unit, rust.wheel_rest.1 / unit);
        rust.wheel_rest.0 %= unit;
        rust.wheel_rest.1 %= unit;

        let steps = [
            (rows, MouseButton::WheelUp, MouseButton::WheelDown),
            (cols, MouseButton::WheelLeft, MouseButton::WheelRight),
        ];
        for (count, positive, negative) in steps {
            let button = if count > 0 { positive } else { negative };
            for step in 0..count.unsigned_abs() {
                if !self.as_mut().report_mouse(MouseKind::Press, button, at, mods) {
                    if step == 0 && matches!(button, MouseButton::WheelUp | MouseButton::WheelDown)
                    {
                        self.as_mut().scroll_rows(count as isize);
                    }
                    break;
                }
            }
        }
    }

    /// Scrolls the history, or presses arrow keys in full-screen programs such
    /// as less, which have none.
    fn scroll_rows(self: Pin<&mut Self>, rows: isize) {
        let Some(session) = &self.session else { return };
        let mut terminal = session.terminal();
        if terminal.is_alternate() {
            if terminal.modes().alternate_scroll {
                let app = terminal.modes().app_cursor;
                let key: &[u8] = match (rows > 0, app) {
                    (true, false) => b"\x1b[A",
                    (true, true) => b"\x1bOA",
                    (false, false) => b"\x1b[B",
                    (false, true) => b"\x1bOB",
                };
                session.write(key.repeat(rows.unsigned_abs()));
            }
            return;
        }
        terminal.scroll_view(rows);
        drop(terminal);
        self.redraw();
    }

    fn scroll_pages(self: Pin<&mut Self>, pages: i32) {
        let Some(session) = &self.session else { return };
        let mut terminal = session.terminal();
        // One row of overlap helps to find where one was.
        let page = terminal.rows().saturating_sub(1).max(1) as isize;
        terminal.scroll_view(pages as isize * page);
        drop(terminal);
        self.redraw();
    }

    // --- Clipboard ------------------------------------------------------------

    fn copy(self: Pin<&mut Self>) {
        let text = self.session.as_ref().and_then(|session| session.terminal().selected_text());
        if let Some(text) = text {
            desktop::set_clipboard(&QString::from(&text), false);
        }
    }

    fn paste(self: Pin<&mut Self>, primary: bool) {
        let text = desktop::clipboard(primary).to_string();
        let Some(session) = self.session.as_ref().filter(|_| !text.is_empty()) else { return };
        let bracketed = session.terminal().modes().bracketed_paste;
        self.send_input(encode_paste(&text, bracketed));
    }
}

fn qt_button(button: i32) -> MouseButton {
    match button {
        LEFT => MouseButton::Left,
        MIDDLE => MouseButton::Middle,
        RIGHT => MouseButton::Right,
        _ => MouseButton::None,
    }
}

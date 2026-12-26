// SPDX-License-Identifier: GPL-3.0-or-later
//! `TerminalView`, the QML element that shows one pane.
//!
//! It draws through its base class `GridItem`, and passes keys, mouse events
//! and sizes from QML on to the pane.

use std::pin::Pin;
use std::sync::Arc;

use cxx_qt::casting::Upcast;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QString, QStringList, QVariant};
use extilon_core::cell::Action;
use extilon_core::input::{
    KeyKind, Mods, MouseButton, MouseEvent, MouseKind, encode_key, encode_mouse, encode_paste,
};
use extilon_core::selection::Granularity;
use extilon_core::terminal::MouseMode;
use extilon_procwatch::{Listener, Node, Usage};
use extilon_render::{GridItem, Painter, View};

use crate::client::{Pane, client};
use crate::mux::{from_qml, object};
use crate::{desktop, fetch, keymap, settings};

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("cxx-qt-lib/qstringlist.h");
        type QStringList = cxx_qt_lib::QStringList;

        include!("cxx-qt-lib/qlist.h");
        #[rust_name = "QListQVariant"]
        type QList_QVariant = cxx_qt_lib::QList<cxx_qt_lib::QVariant>;

        include!("grid_item.h");
        type GridItem = extilon_render::GridItem;
    }

    #[auto_cxx_name]
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[base = GridItem]
        #[qproperty(QString, title)]
        #[qproperty(bool, focused, READ, WRITE = set_focused, NOTIFY)]
        #[qproperty(bool, cursor_blinks)]
        #[qproperty(bool, text_blinks)]
        #[qproperty(bool, over_link)]
        #[qproperty(QString, program)]
        #[qproperty(QString, meter)]
        #[qproperty(QStringList, ports)]
        #[qproperty(bool, root)]
        #[qproperty(bool, paused)]
        #[qproperty(bool, tree_open)]
        #[qproperty(QListQVariant, tree)]
        type TerminalView = super::TerminalViewRust;

        /// Shows a pane from now on.
        #[qinvokable]
        fn start(self: Pin<&mut Self>, pane: i32);

        /// Applies changed settings.
        #[qinvokable]
        fn apply_settings(self: Pin<&mut Self>);

        /// Fits the grid to the item, which has `scale` physical pixels per
        /// logical one. Called by the base class before a frame.
        #[cxx_override]
        fn fit(self: Pin<&mut Self>, width: f64, height: f64, scale: f64);

        /// Something the user should know, in one line.
        #[qsignal]
        fn notice(self: Pin<&mut Self>, text: QString);

        /// Freezes the program in the foreground, or lets it continue.
        #[qinvokable]
        fn toggle_pause(self: &Self);

        /// Shows the fetch above the prompt.
        #[qinvokable]
        fn show_fetch(self: &Self);

        #[qinvokable]
        fn set_focused(self: Pin<&mut Self>, focused: bool);

        #[qinvokable]
        fn set_cursor_on(self: Pin<&mut Self>, on: bool);

        /// Shows or hides blinking text.
        #[qinvokable]
        fn set_blink_off(self: Pin<&mut Self>, off: bool);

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
        fn mouse_press(
            self: Pin<&mut Self>,
            x: f64,
            y: f64,
            button: i32,
            modifiers: i32,
            clicks: i32,
        ) -> bool;

        #[qinvokable]
        fn mouse_move(self: Pin<&mut Self>, x: f64, y: f64, buttons: i32, modifiers: i32);

        /// The mouse has left the pane.
        #[qinvokable]
        fn mouse_left(self: Pin<&mut Self>);

        #[qinvokable]
        fn mouse_release(self: Pin<&mut Self>, x: f64, y: f64, button: i32, modifiers: i32);

        /// Handles the wheel, with angles in Qt's unit of 1/8 degree.
        #[qinvokable]
        fn wheel(self: Pin<&mut Self>, x: f64, y: f64, dx: i32, dy: i32, modifiers: i32);

        /// Scrolls by a number of pages. Positive numbers go back in time.
        #[qinvokable]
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

/// State of a [`ffi::TerminalView`].
#[derive(Default)]
pub struct TerminalViewRust {
    /// The title that the program chose, or its name.
    title: QString,
    focused: bool,
    cursor_blinks: bool,
    text_blinks: bool,
    /// Whether the mouse is on something that can be clicked.
    over_link: bool,
    /// The program in the foreground, or empty for the shell itself.
    program: QString,
    /// What it uses, such as `12% · 84 MB`.
    meter: QString,
    /// Addresses that the programs in this pane listen on.
    ports: QStringList,
    /// Whether one of them runs as root.
    root: bool,
    paused: bool,
    /// The tree is only filled while its panel is open.
    tree_open: bool,
    tree: QList<QVariant>,
    pane: Option<Arc<Pane>>,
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

    fn start(mut self: Pin<&mut Self>, pane: i32) {
        // It can only be missing if it was closed right after it was opened.
        let Some(pane) = client().pane(from_qml(pane)) else { return };
        let config = settings::current();
        let thread = self.qt_thread();
        pane.set_waker(move || {
            // Fails only while the window is closing.
            let _ = thread.queue(Self::update);
        });
        self.as_mut().painter().set_terminal(pane.shared_terminal());
        self.as_mut().painter().set_logo(fetch::logo(&config));
        self.as_mut().set_padding(config.padding);
        self.as_mut().rust_mut().pane = Some(pane);
    }

    fn apply_settings(mut self: Pin<&mut Self>) {
        let config = settings::current();
        self.as_mut().painter().set_logo(fetch::logo(&config));
        self.as_mut().set_padding(config.padding);
        // Another font or padding also changes how many cells there are.
        let item: Pin<&mut GridItem> = self.upcast_pin();
        item.request_fit();
    }

    fn set_padding(self: Pin<&mut Self>, padding: f32) {
        let painter = self.painter();
        painter.set_view(View { padding, ..painter.view().clone() });
    }

    /// Runs on the GUI thread after something in the pane changed.
    fn update(mut self: Pin<&mut Self>) {
        let Some(pane) = self.pane.clone() else { return };
        pane.answer();
        let blinks = pane.terminal().cursor_style().blink;
        self.as_mut().set_title(QString::from(&pane.name()));
        self.as_mut().set_cursor_blinks(blinks);
        self.as_mut().check_text_blinks();
        self.as_mut().set_paused(pane.is_paused());
        self.as_mut().show_processes(&pane);
        self.redraw();
    }

    fn fit(mut self: Pin<&mut Self>, width: f64, height: f64, scale: f64) {
        // Points are 1/72 inch, and Wayland defines an inch as 96 pixels.
        let font = &settings::current().font;
        let size_px = (font.size * 96.0 / 72.0 * scale).round() as u32;
        let metrics = self.as_mut().painter().set_font(&font.family, size_px);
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
        if let Some(pane) = &rust.pane {
            pane.resize(rows, cols, (metrics.cell_width, metrics.cell_height));
        }
        self.redraw();
    }

    // --- Processes ------------------------------------------------------------

    fn show_processes(mut self: Pin<&mut Self>, pane: &Pane) {
        let snapshot = pane.snapshot();
        let (program, meter) = match &snapshot.foreground {
            Some((name, usage)) => (QString::from(name), QString::from(&describe(*usage))),
            None => (QString::default(), QString::default()),
        };
        let ports = addresses(&snapshot.listeners);
        self.as_mut().set_program(program);
        self.as_mut().set_meter(meter);
        self.as_mut().set_ports(ports);
        self.as_mut().set_root(snapshot.root);
        if self.tree_open {
            let mut tree = QList::default();
            snapshot.tree.iter().for_each(|node| tree.append(tree_line(node)));
            self.set_tree(tree);
        }
    }

    fn toggle_pause(&self) {
        if let Some(pane) = &self.pane {
            pane.toggle_pause();
        }
    }

    fn show_fetch(&self) {
        // On another computer, facts about this one would only confuse.
        if self.program.to_string() == "ssh" {
            return;
        }
        if let Some(pane) = &self.pane {
            Arc::clone(pane).show_fetch(settings::current());
        }
    }

    // --- Focus and cursor -----------------------------------------------------

    fn set_focused(mut self: Pin<&mut Self>, focused: bool) {
        if self.focused == focused {
            return;
        }
        self.as_mut().rust_mut().focused = focused;
        self.as_mut().focused_changed();
        if let Some(pane) = &self.pane
            && pane.terminal().modes().focus
        {
            pane.write(if focused { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
        }
        let painter = self.as_mut().painter();
        let mut view = painter.view().clone();
        (view.focused, view.cursor_on) = (focused, true);
        painter.set_view(view);
        self.redraw();
    }

    fn mouse_left(mut self: Pin<&mut Self>) {
        self.as_mut().set_over_link(false);
        self.set_hovered_link(None);
    }

    /// Underlines the link under the mouse, which a program has printed.
    fn set_hovered_link(mut self: Pin<&mut Self>, address: Option<String>) {
        let painter = self.as_mut().painter();
        if painter.view().hovered_link != address {
            let mut view = painter.view().clone();
            view.hovered_link = address;
            painter.set_view(view);
            self.redraw();
        }
    }

    fn set_blink_off(mut self: Pin<&mut Self>, off: bool) {
        let painter = self.as_mut().painter();
        if painter.view().blink_off != off {
            let mut view = painter.view().clone();
            view.blink_off = off;
            painter.set_view(view);
            self.redraw();
        }
    }

    /// Starts or stops the timer for blinking text. Only text in the view
    /// counts, so that it runs only while there is something to blink.
    fn check_text_blinks(mut self: Pin<&mut Self>) {
        let blinks = self.pane.as_ref().is_some_and(|pane| pane.terminal().view_blinks());
        if self.text_blinks != blinks {
            self.as_mut().set_text_blinks(blinks);
            if !blinks {
                self.set_blink_off(false);
            }
        }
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
        let Some(pane) = &self.pane else { return };
        let modes = pane.terminal().key_modes();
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
        let Some(pane) = self.pane.as_ref().filter(|_| !bytes.is_empty()) else { return };
        let moved = {
            let mut terminal = pane.terminal();
            let moved = terminal.view_offset() > 0 || terminal.selection().is_some();
            terminal.scroll_to_bottom();
            terminal.clear_selection();
            moved
        };
        pane.write(bytes);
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
        let Some(pane) = &self.pane else { return (0, 0) };
        let terminal = pane.terminal();
        (row.min(terminal.rows() - 1), col.min(terminal.cols() - 1))
    }

    /// Whether the program reads the mouse itself. Shift keeps it for Extilon.
    fn program_takes_mouse(&self, mods: Mods) -> bool {
        let Some(pane) = &self.pane else { return false };
        pane.terminal().modes().mouse != MouseMode::Off && !mods.contains(Mods::SHIFT)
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
        if !self.program_takes_mouse(mods) {
            return false;
        }
        let Some(pane) = &self.pane else { return false };
        let modes = pane.terminal().modes().clone();
        pane.write(encode_mouse(MouseEvent { kind, button, mods, row, col }, &modes));
        true
    }

    fn mouse_press(
        mut self: Pin<&mut Self>,
        x: f64,
        y: f64,
        button: i32,
        modifiers: i32,
        clicks: i32,
    ) -> bool {
        let at = self.as_mut().cell_at(x, y);
        let mods = keymap::mods(modifiers);
        if self.as_mut().report_mouse(MouseKind::Press, qt_button(button), at, mods) {
            return true;
        }
        match button {
            LEFT => self.start_selecting(at, clicks),
            MIDDLE => self.paste(true),
            _ => {}
        }
        false
    }

    fn start_selecting(mut self: Pin<&mut Self>, at: (usize, usize), clicks: i32) {
        let granularity = match clicks {
            2 => Some(Granularity::Word),
            3 => Some(Granularity::Line),
            _ => None,
        };
        if let Some(pane) = &self.pane {
            let mut terminal = pane.terminal();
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
            let ctrl = keymap::mods(modifiers).contains(Mods::CTRL);
            let action = self.action_at(at);
            let over_link = action.as_ref().is_some_and(|action| opens(action, ctrl));
            self.as_mut().set_over_link(over_link);
            let hovered = match action.as_deref() {
                Some(Action::Link(address)) => Some(address.clone()),
                _ => None,
            };
            self.as_mut().set_hovered_link(hovered);
            self.report_mouse(MouseKind::Move, button, at, keymap::mods(modifiers));
            return;
        };
        if at == origin && !self.selecting {
            return;
        }
        if let Some(pane) = &self.pane {
            let mut terminal = pane.terminal();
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
        let clicked = rust.pressed.take().filter(|_| !rust.selecting);
        rust.selecting = false;
        let ctrl = keymap::mods(modifiers).contains(Mods::CTRL);
        let action = clicked.and_then(|at| self.action_at(at));
        if let Some(action) = action.filter(|action| opens(action, ctrl)) {
            self.act(&action);
            return;
        }
        // Selected text can be pasted with the middle button right away.
        let text = self.pane.as_ref().and_then(|pane| pane.terminal().selected_text());
        if let Some(text) = text {
            desktop::set_clipboard(&QString::from(&text), true);
        }
    }

    /// What a click on a cell does, if anything.
    fn action_at(&self, (row, col): (usize, usize)) -> Option<Arc<Action>> {
        let terminal = self.pane.as_ref()?.terminal();
        terminal.view_cell(row, col)?.extra.as_ref()?.action.clone()
    }

    fn act(self: Pin<&mut Self>, action: &Action) {
        match action {
            Action::Copy(text) => {
                desktop::set_clipboard(&QString::from(text), false);
                self.notice(QString::from(&format!("Copied {text}")));
            }
            Action::OpenDirectory(path) => {
                if !fetch::open_in_oyster(path) {
                    self.notice(QString::from("Oyster is not installed"));
                }
            }
            Action::Link(address) => match desktop::open_link(&QString::from(address)) {
                0 => {}
                1 => {
                    self.notice(QString::from("Extilon opens only web, mail and local file links"))
                }
                _ => self.notice(QString::from(&format!("Nothing could open {address}"))),
            },
        }
    }

    fn wheel(mut self: Pin<&mut Self>, x: f64, y: f64, dx: i32, dy: i32, modifiers: i32) {
        let at = self.as_mut().cell_at(x, y);
        let mods = keymap::mods(modifiers);
        // Programs scroll several rows for each step they are told about, so
        // they get one step per notch.
        let steps_per_notch = if self.program_takes_mouse(mods) { 1 } else { WHEEL_ROWS };
        let unit = WHEEL_NOTCH / steps_per_notch;
        let mut rust = self.as_mut().rust_mut();
        // Touchpads send many small steps, so what is left over is kept.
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
    fn scroll_rows(mut self: Pin<&mut Self>, rows: isize) {
        let Some(pane) = &self.pane else { return };
        let mut terminal = pane.terminal();
        if terminal.is_alternate() {
            if terminal.modes().alternate_scroll {
                let app = terminal.modes().app_cursor;
                let key: &[u8] = match (rows > 0, app) {
                    (true, false) => b"\x1b[A",
                    (true, true) => b"\x1bOA",
                    (false, false) => b"\x1b[B",
                    (false, true) => b"\x1bOB",
                };
                pane.write(key.repeat(rows.unsigned_abs()));
            }
            return;
        }
        terminal.scroll_view(rows);
        drop(terminal);
        self.as_mut().check_text_blinks();
        self.redraw();
    }

    fn scroll_pages(mut self: Pin<&mut Self>, pages: i32) {
        let Some(pane) = &self.pane else { return };
        let mut terminal = pane.terminal();
        // One row of overlap helps to find where one was.
        let page = terminal.rows().saturating_sub(1).max(1) as isize;
        terminal.scroll_view(pages as isize * page);
        drop(terminal);
        self.as_mut().check_text_blinks();
        self.redraw();
    }

    // --- Clipboard ------------------------------------------------------------

    fn copy(self: Pin<&mut Self>) {
        let text = self.pane.as_ref().and_then(|pane| pane.terminal().selected_text());
        if let Some(text) = text {
            desktop::set_clipboard(&QString::from(&text), false);
        }
    }

    fn paste(self: Pin<&mut Self>, primary: bool) {
        let text = desktop::clipboard(primary).to_string();
        let Some(pane) = self.pane.as_ref().filter(|_| !text.is_empty()) else { return };
        let bracketed = pane.terminal().modes().bracketed_paste;
        self.send_input(encode_paste(&text, bracketed));
    }
}

/// What the programs listen on, as in `localhost:3000`.
pub(crate) fn addresses(listeners: &[Listener]) -> QStringList {
    let mut list = QStringList::default();
    for Listener { host, port } in listeners {
        list.append(QString::from(&format!("{host}:{port}")));
    }
    list
}

pub(crate) fn describe(usage: Usage) -> String {
    let megabytes = usage.memory as f64 / 1e6;
    if megabytes < 1000.0 {
        format!("{:.0}% · {megabytes:.0} MB", usage.cpu)
    } else {
        format!("{:.0}% · {:.1} GB", usage.cpu, megabytes / 1000.0)
    }
}

/// A line of the process tree as an object for QML.
fn tree_line(node: &Node) -> QVariant {
    object(&[
        ("depth", QVariant::from(&(node.depth as i32))),
        ("name", QVariant::from(&QString::from(&node.process.name))),
        ("pid", QVariant::from(&node.process.pid)),
        ("usage", QVariant::from(&QString::from(&describe(node.usage)))),
    ])
}

fn qt_button(button: i32) -> MouseButton {
    match button {
        LEFT => MouseButton::Left,
        MIDDLE => MouseButton::Middle,
        RIGHT => MouseButton::Right,
        _ => MouseButton::None,
    }
}

/// Whether a click opens `action`. A link from a program needs Ctrl, so that
/// a program cannot turn a plain click, as on a file name in `ls`, into
/// opening something.
fn opens(action: &Action, ctrl: bool) -> bool {
    !matches!(action, Action::Link(_)) || ctrl
}

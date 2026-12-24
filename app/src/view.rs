// SPDX-License-Identifier: GPL-3.0-or-later
//! `TerminalView`, the QML element that shows one session.
//!
//! It draws through its base class `GridItem`, and passes keys, mouse events
//! and sizes from QML on to the session.

use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};

use cxx_qt::casting::Upcast;
use cxx_qt::{CxxQtType, Threading};
use cxx_qt_lib::{QList, QMap, QMapPair_QString_QVariant, QString, QStringList, QVariant};
use extilon_config::FetchShow;
use extilon_core::cell::Action;
use extilon_core::input::{
    KeyKind, Mods, MouseButton, MouseEvent, MouseKind, encode_key, encode_mouse, encode_paste,
};
use extilon_core::selection::Granularity;
use extilon_core::terminal::{Event, MouseMode};
use extilon_procwatch::{Listener, Node, Snapshot, Usage};
use extilon_render::{GridItem, Painter, View};

use crate::session::Session;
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
        #[qproperty(bool, over_link)]
        #[qproperty(QString, program)]
        #[qproperty(QString, meter)]
        #[qproperty(QStringList, ports)]
        #[qproperty(bool, root)]
        #[qproperty(bool, paused)]
        #[qproperty(bool, tree_open)]
        #[qproperty(QListQVariant, tree)]
        type TerminalView = super::TerminalViewRust;

        /// Starts the shell. `first` is true for the first tab of a window.
        #[qinvokable]
        fn start(self: Pin<&mut Self>, first: bool);

        /// Applies changed settings.
        #[qinvokable]
        fn apply_settings(self: Pin<&mut Self>);

        /// Fits the grid to the item, which has `scale` physical pixels per
        /// logical one. Called by the base class before a frame.
        #[cxx_override]
        fn fit(self: Pin<&mut Self>, width: f64, height: f64, scale: f64);

        /// The shell and everything it started have ended.
        #[qsignal]
        fn exited(self: Pin<&mut Self>);

        #[qsignal]
        fn bell(self: Pin<&mut Self>);

        /// Something the user should know, in one line.
        #[qsignal]
        fn notice(self: Pin<&mut Self>, text: QString);

        /// Measures the processes once and updates the properties about them.
        #[qinvokable]
        fn poll(self: &Self);

        /// What closing this tab would interrupt, or an empty text.
        #[qinvokable]
        fn close_risk(self: &Self) -> QString;

        /// Freezes the program in the foreground, or lets it continue.
        #[qinvokable]
        fn toggle_pause(self: Pin<&mut Self>);

        /// Opens an address from `ports` in the browser.
        #[qinvokable]
        fn open_port(self: &Self, address: &QString);

        /// Shows the fetch above the prompt.
        #[qinvokable]
        fn show_fetch(self: &Self);

        #[qinvokable]
        fn set_focused(self: Pin<&mut Self>, focused: bool);

        #[qinvokable]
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
    /// Whether the mouse is on something that can be clicked.
    over_link: bool,
    /// The program in the foreground, or empty for the shell itself.
    program: QString,
    /// What it uses, such as `12% · 84 MB`.
    meter: QString,
    /// Addresses that the programs in this tab listen on.
    ports: QStringList,
    /// Whether one of them runs as root.
    root: bool,
    paused: bool,
    /// The tree is only filled while its panel is open.
    tree_open: bool,
    tree: QList<QVariant>,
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

    fn start(mut self: Pin<&mut Self>, first: bool) {
        let config = settings::current();
        let session = FIRST_SESSION.lock().ok().and_then(|mut slot| slot.take());
        let session = session.map_or_else(|| start_session(first), Ok);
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
        self.as_mut().painter().set_logo(fetch::logo(&config));
        self.as_mut().set_padding(config.padding);
        self.as_mut().rust_mut().session = Some(session);
    }

    fn apply_settings(mut self: Pin<&mut Self>) {
        let config = settings::current();
        if let Some(session) = &self.session {
            session.configure(&config);
        }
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
        if let Some(session) = &mut rust.session {
            session.resize(rows, cols, (metrics.cell_width, metrics.cell_height));
        }
        self.redraw();
    }

    // --- Processes ------------------------------------------------------------

    fn poll(&self) {
        let Some(session) = &self.session else { return };
        let thread = self.qt_thread();
        session.measure(move |snapshot| {
            let _ = thread.queue(move |view| view.show_processes(&snapshot));
        });
    }

    fn show_processes(mut self: Pin<&mut Self>, snapshot: &Snapshot) {
        let (program, meter) = match &snapshot.foreground {
            Some((name, usage)) => (QString::from(name), QString::from(&describe(*usage))),
            None => (QString::default(), QString::default()),
        };
        let mut ports = QStringList::default();
        for Listener { host, port } in &snapshot.listeners {
            ports.append(QString::from(&format!("{host}:{port}")));
        }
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

    fn close_risk(&self) -> QString {
        let guard = &settings::current().guard;
        let risk = self.session.as_ref().and_then(|session| session.risk(guard));
        risk.map(|risk| QString::from(&risk)).unwrap_or_default()
    }

    fn toggle_pause(mut self: Pin<&mut Self>) {
        let mut rust = self.as_mut().rust_mut();
        let Some(session) = &mut rust.session else { return };
        let result = if session.is_paused() {
            session.resume();
            Ok(())
        } else {
            session.pause()
        };
        let paused = session.is_paused();
        self.as_mut().set_paused(paused);
        if let Err(error) = result {
            self.notice(QString::from(&format!("Cannot pause this program: {error}")));
        }
    }

    fn open_port(&self, address: &QString) {
        desktop::open_url(&QString::from(&format!("http://{address}")));
    }

    fn show_fetch(&self) {
        // On another computer, facts about this one would only confuse.
        if self.program.to_string() == "ssh" {
            return;
        }
        if let Some(session) = &self.session {
            session.show_fetch(settings::current());
        }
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

    /// Whether the program reads the mouse itself. Shift keeps it for Extilon.
    fn program_takes_mouse(&self, mods: Mods) -> bool {
        let Some(session) = &self.session else { return false };
        session.terminal().modes().mouse != MouseMode::Off && !mods.contains(Mods::SHIFT)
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
        let Some(session) = &self.session else { return false };
        let modes = session.terminal().modes().clone();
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
            let over_link = self.action_at(at).is_some();
            self.as_mut().set_over_link(over_link);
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
        let clicked = rust.pressed.take().filter(|_| !rust.selecting);
        rust.selecting = false;
        if let Some(action) = clicked.and_then(|at| self.action_at(at)) {
            self.act(&action);
            return;
        }
        // Selected text can be pasted with the middle button right away.
        let text = self.session.as_ref().and_then(|session| session.terminal().selected_text());
        if let Some(text) = text {
            desktop::set_clipboard(&QString::from(&text), true);
        }
    }

    /// What a click on a cell does, if anything.
    fn action_at(&self, (row, col): (usize, usize)) -> Option<Arc<Action>> {
        let terminal = self.session.as_ref()?.terminal();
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

/// Starts a shell, with the fetch if this tab should have it.
pub(crate) fn start_session(first: bool) -> io::Result<Session> {
    let config = settings::current();
    let session = Session::start(None, &config)?;
    let show = match config.fetch.show {
        FetchShow::FirstTab => first,
        FetchShow::EveryTab => true,
        FetchShow::Never => false,
    };
    if show {
        session.show_fetch(config);
    }
    Ok(session)
}

fn describe(usage: Usage) -> String {
    let megabytes = usage.memory as f64 / 1e6;
    if megabytes < 1000.0 {
        format!("{:.0}% · {megabytes:.0} MB", usage.cpu)
    } else {
        format!("{:.0}% · {:.1} GB", usage.cpu, megabytes / 1000.0)
    }
}

/// A line of the process tree as an object for QML.
fn tree_line(node: &Node) -> QVariant {
    let mut line = QMap::<QMapPair_QString_QVariant>::default();
    let mut set = |name: &str, value: QVariant| line.insert(QString::from(name), value);
    set("depth", QVariant::from(&(node.depth as i32)));
    set("name", QVariant::from(&QString::from(&node.process.name)));
    set("pid", QVariant::from(&node.process.pid));
    set("usage", QVariant::from(&QString::from(&describe(node.usage))));
    QVariant::from(&line)
}

fn qt_button(button: i32) -> MouseButton {
    match button {
        LEFT => MouseButton::Left,
        MIDDLE => MouseButton::Middle,
        RIGHT => MouseButton::Right,
        _ => MouseButton::None,
    }
}

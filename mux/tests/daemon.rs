// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs a real daemon with real shells, and talks to it like a window does.

use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use extilon_core::terminal::{CursorStyle, Patch, Terminal};
use extilon_layout::{Axis, Direction, Layout};
use extilon_mux::Server;
use extilon_proto::{
    ConnectError, Connection, HELLO_LEN, Named, PaneId, PaneSize, Session, SessionInfo, Settings,
    Start, Target, ToDaemon, ToWindow, VERSION, hello,
};

const TIMEOUT: Duration = Duration::from_secs(5);

/// A daemon of its own for a test.
struct Daemon {
    dir: PathBuf,
    thread: JoinHandle<()>,
}

impl Daemon {
    /// The server of a window that keeps its shells to itself.
    fn private() -> (PathBuf, JoinHandle<()>) {
        let (server, name) = Server::bind_private().expect("binds");
        (name, thread::spawn(|| server.run().expect("runs")))
    }

    fn dir(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("extilon-mux-{name}-{}", std::process::id()))
    }

    fn start(name: &str) -> Self {
        let dir = Self::dir(name);
        let server = Server::bind(&dir.join("mux.sock")).expect("binds").expect("is the only one");
        Self { dir, thread: thread::spawn(|| server.run().expect("runs")) }
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("mux.sock")
    }

    fn connect(&self) -> Window {
        Window::connect(&self.socket())
    }

    fn window(&self, session: Named) -> Window {
        Window::open(&self.socket(), session, Start { cwd: Some("/".into()), command: None })
    }

    fn window_with(&self, session: Named, start: Start) -> Window {
        Window::open(&self.socket(), session, start)
    }

    /// Waits for the daemon to end by itself.
    fn finish(self) {
        let start = Instant::now();
        while !self.thread.is_finished() {
            assert!(start.elapsed() < TIMEOUT, "the daemon still runs");
            thread::sleep(Duration::from_millis(5));
        }
        self.thread.join().expect("no panic");
        assert!(!self.dir.join("mux.sock").exists());
        std::fs::remove_dir_all(self.dir).expect("only the lock is left");
    }
}

/// A window without a picture.
struct Window {
    connection: Connection,
    session: Option<Session>,
    terminals: BTreeMap<PaneId, Terminal>,
}

impl Window {
    fn connect(socket: &std::path::Path) -> Self {
        let connection = Connection::open(socket).expect("connects");
        // A test that waits in vain should fail instead of hanging.
        let socket = connection.sender().expect("fd");
        socket.set_read_timeout(Some(TIMEOUT)).expect("a valid time");
        Window { connection, session: None, terminals: BTreeMap::new() }
    }

    fn open(socket: &std::path::Path, session: Named, start: Start) -> Self {
        let mut window = Self::connect(socket);
        window.send(ToDaemon::Settings(Settings {
            palette: Box::default(),
            cursor: CursorStyle::default(),
            scrollback: 1000,
            guard: vec!["sleep".into()],
        }));
        // A plain shell, because the user's own one may do anything.
        let env = [("SHELL", "/bin/sh"), ("PATH", "/usr/bin:/bin"), ("PS1", "$ ")];
        let env = env.map(|(name, value)| (name.into(), value.into())).to_vec();
        window.send(ToDaemon::Attach { session, start: Layout::Pane(start), env });
        window.wait(|window| window.session.is_some());
        window
    }

    fn send(&mut self, message: ToDaemon) {
        self.connection.send(&message).expect("the daemon listens");
    }

    /// Handles one message, and returns it if it was not about the screen.
    fn receive(&mut self) -> Option<ToWindow> {
        let message = self.connection.receive();
        match message.unwrap_or_else(|error| panic!("{error}: {:#?}", self.all_text())) {
            ToWindow::Update { pane, update } => {
                self.terminals.entry(pane).or_insert_with(|| Terminal::new(1, 1, 0)).apply(update);
                None
            }
            ToWindow::Session(session) => {
                self.session = Some(session);
                None
            }
            other => Some(other),
        }
    }

    fn wait(&mut self, mut ready: impl FnMut(&Self) -> bool) {
        let start = Instant::now();
        while !ready(self) {
            assert!(start.elapsed() < TIMEOUT, "{:?} {:#?}", self.session, self.all_text());
            self.receive();
        }
    }

    /// Waits for a message that is not about the screen.
    fn answer(&mut self) -> ToWindow {
        let start = Instant::now();
        loop {
            assert!(start.elapsed() < TIMEOUT, "no answer");
            match self.receive() {
                Some(ToWindow::Opened { .. }) | None => {}
                Some(message) => return message,
            }
        }
    }

    fn session(&self) -> &Session {
        self.session.as_ref().expect("attached")
    }

    /// The panes of the tab in front.
    fn panes(&self) -> Vec<PaneId> {
        let session = self.session();
        let tab = session.tabs.iter().find(|tab| tab.id == session.current).expect("a tab");
        tab.layout.panes().into_iter().copied().collect()
    }

    fn focus(&self) -> PaneId {
        let session = self.session();
        session.tabs.iter().find(|tab| tab.id == session.current).expect("a tab").focus
    }

    fn type_text(&mut self, text: &str) {
        let pane = self.focus();
        self.send(ToDaemon::Input { pane, bytes: text.as_bytes().to_vec() });
    }

    /// Everything in a pane, scrollback included, without spaces at the end of
    /// lines.
    fn text(&self, pane: PaneId) -> String {
        let mut text = String::new();
        let Some(terminal) = self.terminals.get(&pane) else { return text };
        for row in terminal.grid().line_ids().filter_map(|id| terminal.grid().line(id)) {
            row.cells.iter().for_each(|cell| cell.push_text(&mut text));
            if !row.wrapped {
                text.truncate(text.trim_end_matches(' ').len());
                text.push('\n');
            }
        }
        text
    }

    fn all_text(&self) -> Vec<String> {
        self.terminals.keys().map(|pane| self.text(*pane)).collect()
    }

    fn wait_for_text(&mut self, text: &str) {
        self.wait(|window| window.text(window.focus()).contains(text));
    }

    /// Waits until this program is in the foreground of the pane in focus.
    fn wait_for_program(&mut self, program: &str) {
        let start = Instant::now();
        loop {
            self.send(ToDaemon::Measure(vec![self.focus()]));
            let ToWindow::Processes { snapshot, .. } = self.answer() else { panic!("no answer") };
            if snapshot.foreground.is_some_and(|(name, _)| name == program) {
                return;
            }
            assert!(start.elapsed() < TIMEOUT, "{program} is not in the foreground");
            thread::sleep(Duration::from_millis(10));
        }
    }

    fn resize(&mut self, rows: u16, cols: u16) {
        let pane = self.focus();
        self.send(ToDaemon::Resize { pane, size: PaneSize { rows, cols, cell: (10, 20) } });
    }

    fn kill(&mut self, name: &str) -> ToWindow {
        self.send(ToDaemon::Close { target: Target::Session(name.into()), anyway: true });
        self.answer()
    }

    /// Ends the session. Waits for that, because the kernel throws away what a
    /// program has sent if it hangs up without reading everything.
    fn end(mut self) {
        let name = self.session().name.clone();
        assert_eq!(self.kill(&name), ToWindow::Ended);
    }
}

#[test]
fn a_shell_runs_and_the_daemon_ends_with_it() {
    let daemon = Daemon::start("shell");
    let mut window = daemon.window(Named::Any);
    assert_eq!(window.session().name, "1");
    window.resize(30, 100);
    // The sum keeps the typed command itself from matching.
    window.type_text("echo $((40+2))-$(stty size | tr ' ' x)-$(pwd)-$EXTILON_SESSION\n");
    window.wait_for_text("42-30x100-/-1");
    window.type_text("exit\n");
    assert_eq!(window.answer(), ToWindow::Ended);
    daemon.finish();
}

#[test]
fn everything_is_still_there_after_the_window_was_closed() {
    let daemon = Daemon::start("reattach");
    let mut window = daemon.window(Named::Name("work".into()));
    // Typed before the prompt, the echo of the command would come first and
    // the prompt would land in front of "100".
    window.wait_for_text("$");
    window.type_text("seq 100 400; sleep 0.5; echo do''ne\n");
    window.wait_for_text("\n400\n");
    let pane = window.focus();
    // Like `kill -9`: no goodbye, just a connection that is gone.
    drop(window);
    thread::sleep(Duration::from_millis(700));

    // Without a name, it is the session left last.
    let mut window = daemon.window(Named::Any);
    assert_eq!((window.session().name.as_str(), window.focus()), ("work", pane));
    window.wait_for_text("\ndone\n");
    window.wait_for_text("\n100\n101\n");
    window.end();
    daemon.finish();
}

#[test]
fn windows_show_different_sessions_or_the_same() {
    let daemon = Daemon::start("windows");
    let mut one = daemon.window(Named::Any);
    let mut other = daemon.window(Named::Any);
    assert_eq!((one.session().name.as_str(), other.session().name.as_str()), ("1", "2"));

    let mut twin = daemon.window(Named::Name("1".into()));
    one.resize(40, 100);
    twin.resize(20, 120);
    thread::sleep(Duration::from_millis(50));
    one.type_text("stty size\n");
    one.wait_for_text("20 100");
    twin.wait_for_text("20 100");
    // The one that is left gets its full size back.
    drop(twin);
    one.wait(|window| window.terminals[&window.focus()].rows() == 40);

    let mut list = daemon.connect();
    list.send(ToDaemon::List);
    let info = |name: &str| SessionInfo {
        name: name.into(),
        tabs: 1,
        panes: 1,
        windows: 1,
        running: true,
    };
    assert_eq!(list.answer(), ToWindow::Sessions(vec![info("1"), info("2")]));
    assert_eq!(list.kill("2"), ToWindow::Sessions(vec![info("1")]));
    assert_eq!(other.answer(), ToWindow::Ended);
    assert!(matches!(list.kill("nobody"), ToWindow::Failed(text) if text.contains("nobody")));
    drop(list);
    one.end();
    daemon.finish();
}

#[test]
fn panes_split_move_and_close() {
    let daemon = Daemon::start("panes");
    let mut window = daemon.window(Named::Any);
    let first = window.focus();
    window.type_text("cd /usr\n");
    window.wait_for_text("cd /usr");
    thread::sleep(Duration::from_millis(100));
    window.send(ToDaemon::Split { pane: first, axis: Axis::Right });
    window.wait(|window| window.panes().len() == 2);
    let second = window.focus();
    assert_ne!(first, second);
    // It starts where the other one is.
    window.type_text("echo in:$(pwd)\n");
    window.wait_for_text("in:/usr");

    window.send(ToDaemon::ToggleZoom);
    window.wait(|window| window.session().tabs[0].zoomed);
    window.send(ToDaemon::FocusTowards(Direction::Left));
    window.wait(|window| window.focus() == first && !window.session().tabs[0].zoomed);
    let before = window.session().tabs[0].layout.clone();
    window.send(ToDaemon::Grow(Direction::Right));
    window.wait(|window| window.session().tabs[0].layout != before);

    let layout = Layout::split(
        Axis::Down,
        0.5,
        Layout::Pane(Start { cwd: Some("/etc".into()), command: Some("pwd; exec cat".into()) }),
        Layout::Pane(Start::default()),
    );
    window.send(ToDaemon::NewTab { session: None, layout });
    window.wait(|window| window.session().tabs.len() == 2 && window.panes().len() == 2);
    window.wait_for_text("/etc");
    window.type_text("cat runs\n");
    window.wait_for_text("cat runs\ncat runs\n");
    // Ctrl+C ends the command, and a shell takes over below its text.
    window.type_text("\x03");
    window.wait_for_text("\n$\n");
    window.type_text("echo $((6*7))now\n");
    window.wait_for_text("42now");
    assert!(window.text(window.focus()).starts_with("/etc\n"));

    let tab = window.session().current;
    window.send(ToDaemon::Close { target: Target::Tab(tab), anyway: false });
    window.wait(|window| window.session().tabs.len() == 1);
    window.send(ToDaemon::Close { target: Target::Pane(first), anyway: false });
    window.wait(|window| window.panes() == [second]);
    window.type_text("exit\n");
    assert_eq!(window.answer(), ToWindow::Ended);
    daemon.finish();
}

#[test]
fn processes_are_measured_and_paused() {
    let daemon = Daemon::start("processes");
    let mut window = daemon.window(Named::Any);
    let pane = window.focus();
    window.type_text("i=0; while [ $i -lt 9999 ]; do i=$((i+1)); echo n=$i; sleep 0.01; done\n");
    window.wait_for_text("n=10\n");
    window.send(ToDaemon::Measure(vec![pane]));
    let ToWindow::Processes { snapshot, .. } = window.answer() else { panic!("no snapshot") };
    assert_eq!(snapshot.tree[0].process.name, "sh");

    window.send(ToDaemon::SetPaused { pane, paused: true });
    window.wait(|window| window.session().paused == [pane]);
    // Two answers apart, so everything printed before the pause has arrived.
    let mut measure = || {
        thread::sleep(Duration::from_millis(100));
        window.send(ToDaemon::Measure(vec![pane]));
        window.answer();
        window.text(pane)
    };
    assert_eq!(measure(), measure());
    window.send(ToDaemon::SetPaused { pane, paused: false });
    window.wait(|window| window.session().paused.is_empty());
    let before = window.text(pane);
    window.wait(|window| window.text(pane) != before);

    window.end();
    daemon.finish();
}

#[test]
fn a_program_on_the_guard_list_is_not_closed_by_accident() {
    let daemon = Daemon::start("guard");
    let mut window = daemon.window(Named::Any);
    let pane = window.focus();
    window.type_text("sleep 60\n");
    window.wait_for_program("sleep");
    let target = Target::Pane(pane);
    window.send(ToDaemon::Close { target: target.clone(), anyway: false });
    let reason = "sleep is still running".into();
    assert_eq!(window.answer(), ToWindow::Risky { target: target.clone(), reason });
    window.send(ToDaemon::Close { target, anyway: true });
    assert_eq!(window.answer(), ToWindow::Ended);
    daemon.finish();
}

#[test]
fn a_command_of_a_layout_counts_as_a_program() {
    let daemon = Daemon::start("command");
    let start = Start { cwd: Some("/".into()), command: Some("sleep 60".into()) };
    let mut window = daemon.window_with(Named::Any, start);
    let pane = window.focus();
    window.wait_for_program("sleep");
    window.send(ToDaemon::Close { target: Target::Pane(pane), anyway: false });
    assert!(matches!(window.answer(), ToWindow::Risky { .. }));
    window.end();
    daemon.finish();
}

#[test]
fn a_flood_does_not_hold_up_another_pane_and_ends_complete() {
    let daemon = Daemon::start("flood");
    let mut window = daemon.window(Named::Any);
    let first = window.focus();
    window.type_text("seq 1 300000; echo e''nd\n");
    window.send(ToDaemon::Split { pane: first, axis: Axis::Down });
    window.wait(|window| window.panes().len() == 2);
    window.type_text("echo $((40+2))ok\n");
    window.wait_for_text("42ok");
    window.wait(|window| window.text(first).contains("\n300000\nend\n"));
    window.wait(|window| window.text(first).contains("\n299100\n299101\n"));
    window.end();
    daemon.finish();
}

#[test]
fn rows_of_the_window_go_above_the_prompt() {
    let daemon = Daemon::start("insert");
    let mut window = daemon.window(Named::Any);
    window.wait_for_text("$\n");
    let mut fetch = Terminal::new(1, 20, 0);
    fetch.feed(b"\x1b[1mKernel");
    let rows = Patch::from_rows(&[fetch.grid().row(0).clone()]);
    let pane = window.focus();
    window.send(ToDaemon::Insert { pane, rows });
    window.wait_for_text("Kernel\n$\n");
    window.end();
    daemon.finish();
}

#[test]
fn only_the_user_gets_in_and_only_with_the_right_version() {
    let daemon = Daemon::start("door");
    let mode = |name: &str| {
        let path = daemon.dir.join(name);
        std::fs::metadata(path).expect("exists").permissions().mode() & 0o777
    };
    assert_eq!((mode("."), mode("mux.sock")), (0o700, 0o600));
    let socket = daemon.dir.join("mux.sock");
    assert!(Server::bind(&socket).expect("no error").is_none(), "one daemon is enough");

    let window = daemon.window(Named::Any);
    // A window from the future: it learns our version, and nothing else.
    let mut stream = UnixStream::connect(&socket).expect("connects");
    stream.write_all(&hello(VERSION + 1)).expect("sends");
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).expect("the daemon hangs up");
    assert_eq!(answer, hello(VERSION));
    assert_eq!(answer.len(), HELLO_LEN);

    // Garbage after a correct greeting ends the connection, not the daemon.
    let mut stream = UnixStream::connect(&socket).expect("connects");
    stream.write_all(&hello(VERSION)).expect("sends");
    stream.write_all(&[0xff; 64]).expect("sends");
    stream.read_to_end(&mut answer).expect("the daemon hangs up");
    window.end();
    daemon.finish();
    assert!(matches!(Connection::open(&socket), Err(ConnectError::NotRunning)));
}

#[test]
fn a_window_hands_its_shells_to_the_daemon() {
    let (private, server) = Daemon::private();
    let mut window = Window::open(&private, Named::New, Start::default());
    window.wait_for_text("$");
    window.type_text("X=$((6*7)); printf '\\033[31mred'; tput sc 2>/dev/null; echo\n");
    window.wait_for_text("red");
    window.send(ToDaemon::Split { pane: window.focus(), axis: Axis::Right });
    window.wait(|window| window.panes().len() == 2);

    let daemon = Daemon::start("adopt");
    window.send(ToDaemon::Keep { to: daemon.socket().to_string_lossy().into_owned() });
    let ToWindow::Moved { socket, session } = window.answer() else { panic!("not moved") };
    assert_eq!(socket, daemon.socket().to_string_lossy());
    // The window's own server has nothing left, and ends.
    let start = Instant::now();
    while !server.is_finished() {
        assert!(start.elapsed() < TIMEOUT, "the window's server still runs");
        thread::sleep(Duration::from_millis(5));
    }

    let mut kept = daemon.window(Named::Name(session.clone()));
    assert_eq!(kept.session().name, session);
    assert_eq!(kept.panes().len(), 2, "the split came along");
    kept.send(ToDaemon::Focus(kept.panes()[0]));
    kept.wait(|window| window.focus() == window.panes()[0]);
    // The same shell, with what it printed before.
    kept.wait_for_text("red");
    kept.type_text("echo $X-$EXTILON_SESSION\n");
    kept.wait_for_text(&format!("42-{session}"));
    kept.end();
    daemon.finish();
}

#[test]
fn a_saved_session_starts_again_in_its_directories() {
    use extilon_proto::saved::{self, Saved};
    let pane = |cwd: &str| Layout::Pane(Start { cwd: Some(cwd.into()), command: None });
    let saved = |name: &str| Saved {
        name: name.into(),
        tabs: vec![pane("/"), Layout::split(Axis::Right, 0.5, pane("/tmp"), pane("/"))],
        current: 1,
    };
    // The daemon reads the file when it starts.
    let dir = Daemon::dir("saved");
    std::fs::create_dir_all(&dir).expect("a directory");
    let file = saved::file_for(&dir.join("mux.sock")).expect("a path");
    saved::store(&file, &[saved("work"), saved("old")]).expect("writes");
    let daemon = Daemon::start("saved");

    let mut window = daemon.connect();
    window.send(ToDaemon::List);
    let ToWindow::Sessions(sessions) = window.answer() else { panic!("no list") };
    let names: Vec<_> = sessions.iter().map(|info| (info.name.as_str(), info.running)).collect();
    assert_eq!(names, [("work", false), ("old", false)]);
    assert_eq!((sessions[0].tabs, sessions[0].panes), (2, 3));
    let ToWindow::Sessions(sessions) = window.kill("old") else { panic!("no list") };
    assert_eq!(sessions.len(), 1, "forgotten");

    let mut work = daemon.window(Named::Name("work".into()));
    assert_eq!(work.session().tabs.len(), 2);
    assert_eq!(work.session().current, work.session().tabs[1].id, "the same tab in front");
    work.send(ToDaemon::Focus(work.panes()[0]));
    work.wait(|window| window.focus() == window.panes()[0]);
    work.wait_for_text("$");
    work.type_text("pwd\n");
    work.wait_for_text("/tmp");
    work.end();
    drop(window);
    daemon.finish();
    assert_eq!(saved::load(&file), Vec::new(), "nothing is left to start again");
    std::fs::remove_dir_all(dir).ok();
}

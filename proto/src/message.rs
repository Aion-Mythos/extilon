// SPDX-License-Identifier: GPL-3.0-or-later
//! Every message, and the types inside.
//!
//! Changing anything here changes the format, so it needs a new
//! [`VERSION`](crate::VERSION).

use extilon_core::color::Palette;
use extilon_core::terminal::{CursorStyle, Patch, Update};
use extilon_layout::{Axis, Direction, Layout};
use extilon_procwatch::Snapshot;
use serde::{Deserialize, Serialize};

/// Names a pane for as long as the daemon runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct PaneId(pub u32);

/// Names a tab for as long as the daemon runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct TabId(pub u32);

/// What the daemon needs to know from the user's configuration. It does not
/// read the files itself, so it needs no Lua.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    /// The colours of the theme, because programs can ask for them.
    pub palette: Box<Palette>,
    /// The cursor that programs get unless they choose one.
    pub cursor: CursorStyle,
    /// Rows of history per pane.
    pub scrollback: usize,
    /// Programs that should not be closed by accident.
    pub guard: Vec<String>,
}

/// How a new pane starts.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Start {
    /// Its working directory. `None` takes that of the pane in focus.
    pub cwd: Option<String>,
    /// A command for the shell to run first. The shell stays when it ends.
    pub command: Option<String>,
}

/// Which session a window wants to show.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Named {
    /// The one that was left last and has no window, or else a new one.
    Any,
    /// A new one.
    New,
    /// The one with this name, which is created if it does not exist.
    Name(String),
}

/// The size of a pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneSize {
    /// Number of rows.
    pub rows: u16,
    /// Number of columns.
    pub cols: u16,
    /// Width and height of a cell in pixels.
    pub cell: (u16, u16),
}

/// Something that can be closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Target {
    /// A pane. The last one takes its tab with it, and the last tab its session.
    Pane(PaneId),
    /// A tab with all its panes.
    Tab(TabId),
    /// The session with this name.
    Session(String),
}

/// What a window, or the command line, tells the daemon.
///
/// Whatever does not name a session is about the one the window is attached to.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(missing_docs, reason = "each message describes its fields")]
pub enum ToDaemon {
    /// The configuration, before anything else and after every change.
    Settings(Settings),
    /// Shows a session in this window. `start` and `env`, the environment of
    /// new shells, are used if the session is new.
    Attach { session: Named, start: Layout<Start>, env: Vec<(String, String)> },
    /// Asks for all sessions.
    List,
    /// Opens a tab, in the named session or the attached one.
    NewTab { session: Option<String>, layout: Layout<Start> },
    /// Shows another tab.
    SelectTab(TabId),
    /// Divides a pane and starts a shell in the new half.
    Split { pane: PaneId, axis: Axis },
    /// Closes something. Unless `anyway` is set, the daemon first checks
    /// whether that would interrupt a program on the guard list.
    Close { target: Target, anyway: bool },
    /// Gives a pane the focus.
    Focus(PaneId),
    /// Moves the focus to the pane beside the current one.
    FocusTowards(Direction),
    /// Moves the divider beside the pane in focus.
    Grow(Direction),
    /// Moves a divider, numbered as in `extilon_layout::Divider`.
    SetRatio { tab: TabId, divider: usize, ratio: f32 },
    /// Lets the pane in focus fill the tab, or ends that.
    ToggleZoom,
    /// Bytes for the program in a pane, as from a keyboard.
    Input { pane: PaneId, bytes: Vec<u8> },
    /// How large a pane is in this window.
    Resize { pane: PaneId, size: PaneSize },
    /// Rows to write above the prompt, for the fetch.
    Insert { pane: PaneId, rows: Vec<Patch> },
    /// Asks for the processes in some panes.
    Measure(Vec<PaneId>),
    /// Freezes the program in a pane, or lets it continue.
    SetPaused { pane: PaneId, paused: bool },
    /// Moves the attached session, with every shell in it, to the daemon at
    /// the socket `to`, so that it keeps running after the window closes.
    Keep { to: String },
    /// Takes over a session from another process. The master ends of the
    /// PTYs come along with this message, one per pane and in this order.
    Adopt { session: Session, env: Vec<(String, String)>, panes: Vec<Adopted> },
}

/// A pane on its way to another process. Its PTY travels beside it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Adopted {
    /// Its ID in the process that it leaves.
    pub id: PaneId,
    /// The whole terminal, encoded.
    pub terminal: Vec<u8>,
    /// The process ID of its shell.
    pub shell_pid: u32,
    /// Its size.
    pub size: PaneSize,
    /// Input that the program did not read yet.
    pub unsent: Vec<u8>,
    /// The process groups that a pause has stopped, in that order.
    pub paused: Vec<u32>,
    /// The shell that follows the command of a layout, if it is still
    /// running that command.
    pub next: Option<NextShell>,
}

/// Where the shell starts that follows the command of a layout.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NextShell {
    /// Its environment.
    pub env: Vec<(String, String)>,
    /// Its working directory.
    pub cwd: Option<String>,
}

/// A tab as a window has to show it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tab {
    /// Its ID.
    pub id: TabId,
    /// Its panes.
    pub layout: Layout<PaneId>,
    /// The pane that gets the keys.
    pub focus: PaneId,
    /// Whether that pane fills the tab.
    pub zoomed: bool,
}

/// A session as a window has to show it. There is always at least one tab.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    /// Its name.
    pub name: String,
    /// Its tabs, from left to right.
    pub tabs: Vec<Tab>,
    /// The tab in front.
    pub current: TabId,
    /// The panes whose program is paused.
    pub paused: Vec<PaneId>,
}

/// A line of `extilon ls`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionInfo {
    /// Its name.
    pub name: String,
    /// Number of tabs.
    pub tabs: usize,
    /// Number of panes in all tabs.
    pub panes: usize,
    /// Number of windows that show it.
    pub windows: usize,
    /// False if it was only saved, after the daemon ended. Its shells start
    /// again when it is attached.
    pub running: bool,
}

/// What the daemon tells a window, or the command line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(missing_docs, reason = "each message describes its fields")]
pub enum ToWindow {
    /// The attached session, after attaching and after every change.
    Session(Session),
    /// This window has opened a tab, whose first pane this is.
    Opened { pane: PaneId, new_session: bool },
    /// What changed in the terminal of a pane.
    Update { pane: PaneId, update: Update },
    /// A program put this into the clipboard.
    Copy(String),
    /// The answer to `Measure`, one for each pane.
    Processes { pane: PaneId, snapshot: Snapshot },
    /// Something was not closed, because that would interrupt `reason`.
    Risky { target: Target, reason: String },
    /// The answer to `List`, and to closing a session by its name.
    Sessions(Vec<SessionInfo>),
    /// Something did not work, in words for the user.
    Failed(String),
    /// The attached session has ended.
    Ended,
    /// The answer to `Adopt`: the name that the session has now.
    Adopted { name: String },
    /// The attached session now runs in the daemon at `socket`, under the
    /// name `session`. This connection ends.
    Moved { socket: String, session: String },
}

#[cfg(test)]
mod tests {
    use extilon_core::terminal::{Mirror, Terminal};

    use super::*;
    use crate::{Decoder, encode};

    /// Sends messages through the encoder and back.
    fn round_trip<M>(messages: Vec<M>)
    where
        M: Serialize + serde::de::DeserializeOwned + PartialEq + std::fmt::Debug,
    {
        let mut decoder = Decoder::default();
        for message in messages {
            decoder.push(&encode(&message));
            let received: M = decoder.next_message().expect("valid").expect("complete");
            assert_eq!(received, message);
        }
        assert!(matches!(decoder.next_message::<M>(), Ok(None)));
    }

    fn plan() -> Layout<Start> {
        let edit = Start { cwd: Some("/home".into()), command: Some("nvim .".into()) };
        Layout::split(Axis::Down, 0.7, Layout::Pane(edit), Layout::Pane(Start::default()))
    }

    #[test]
    fn everything_for_the_daemon_survives_the_trip() {
        let pane = PaneId(7);
        let settings = Settings {
            palette: Box::default(),
            cursor: CursorStyle::default(),
            scrollback: 10_000,
            guard: vec!["pacman".into()],
        };
        let env = vec![("SHELL".to_owned(), "/bin/zsh".to_owned())];
        let mut messages = vec![
            ToDaemon::Settings(settings),
            ToDaemon::List,
            ToDaemon::NewTab { session: Some("work".into()), layout: plan() },
            ToDaemon::SelectTab(TabId(3)),
            ToDaemon::Split { pane, axis: Axis::Right },
            ToDaemon::Focus(pane),
            ToDaemon::SetRatio { tab: TabId(3), divider: 2, ratio: 0.25 },
            ToDaemon::ToggleZoom,
            ToDaemon::Input { pane, bytes: b"ls\r\x1b[A\xff".to_vec() },
            ToDaemon::Resize { pane, size: PaneSize { rows: 50, cols: 200, cell: (9, 21) } },
            ToDaemon::Insert { pane, rows: Patch::from_rows(&rows()) },
            ToDaemon::Measure(vec![pane, PaneId(300)]),
            ToDaemon::SetPaused { pane, paused: true },
            ToDaemon::Keep { to: "/run/user/1000/extilon/mux.sock".into() },
            ToDaemon::Adopt {
                session: session(),
                env: env.clone(),
                panes: vec![Adopted {
                    id: pane,
                    terminal: vec![1, 2, 3],
                    shell_pid: 4242,
                    size: PaneSize { rows: 50, cols: 200, cell: (9, 21) },
                    unsent: b"ls\r".to_vec(),
                    paused: vec![4243],
                    next: Some(NextShell { env: env.clone(), cwd: Some("/home".into()) }),
                }],
            },
        ];
        for session in [Named::Any, Named::New, Named::Name("work".into())] {
            messages.push(ToDaemon::Attach { session, start: plan(), env: env.clone() });
        }
        for target in [Target::Pane(pane), Target::Tab(TabId(1)), Target::Session("a".into())] {
            messages.push(ToDaemon::Close { target, anyway: false });
        }
        for to in [Direction::Left, Direction::Right, Direction::Up, Direction::Down] {
            messages.extend([ToDaemon::FocusTowards(to), ToDaemon::Grow(to)]);
        }
        round_trip(messages);
    }

    #[test]
    fn everything_for_a_window_survives_the_trip() {
        let pane = PaneId(7);
        let info =
            SessionInfo { name: "work".into(), tabs: 1, panes: 2, windows: 0, running: true };
        let update = Mirror::default().update(&terminal()).expect("the first update");
        round_trip(vec![
            ToWindow::Session(session()),
            ToWindow::Opened { pane, new_session: true },
            ToWindow::Update { pane, update },
            ToWindow::Copy("text\nwith ümläuts".into()),
            ToWindow::Processes { pane, snapshot: snapshot() },
            ToWindow::Risky { target: Target::Tab(TabId(1)), reason: "pacman is running".into() },
            ToWindow::Sessions(vec![info]),
            ToWindow::Failed("no such session".into()),
            ToWindow::Ended,
            ToWindow::Adopted { name: "2".into() },
            ToWindow::Moved { socket: "@extilon-1".into(), session: "2".into() },
        ]);
    }

    fn session() -> Session {
        let pane = PaneId(7);
        let layout = Layout::split(Axis::Right, 0.4, Layout::Pane(pane), Layout::Pane(PaneId(8)));
        Session {
            name: "work".into(),
            tabs: vec![Tab { id: TabId(1), layout, focus: pane, zoomed: true }],
            current: TabId(1),
            paused: vec![PaneId(8)],
        }
    }

    /// Text in every colour and style that has a special representation.
    fn terminal() -> Terminal {
        let mut terminal = Terminal::new(5, 30, 10);
        terminal.feed(
            "\x1b]2;title\x07\x1b[1;4:3;31;48;5;200mred\x1b[38;2;1;2;3;58;2;4;5;6mrgb\x1b[0m \
             漢字 e\u{301}\r\n\x1b[?1h\x1b[?1003h\x1b[4 q\x1b[=3u"
                .as_bytes(),
        );
        terminal
    }

    /// The same with what only the fetch uses.
    fn rows() -> Vec<extilon_core::grid::Row> {
        use extilon_core::cell::{Action, ImageTile};
        let terminal = terminal();
        let mut row = terminal.grid().row(0).clone();
        row.cells[0].extra_mut().image = Some(ImageTile { col: 1, row: 2 });
        row.cells[1].extra_mut().action = Some(Action::Copy("1.2.3".into()).into());
        row.cells[2].extra_mut().action = Some(Action::OpenDirectory("/".into()).into());
        vec![row, terminal.grid().row(1).clone()]
    }

    /// Real processes: this test and whatever runs below it.
    fn snapshot() -> Snapshot {
        let own = std::process::id().cast_signed();
        let mut snapshot = extilon_procwatch::Watcher::new(own).measure(None);
        assert!(!snapshot.tree.is_empty());
        snapshot.foreground = Some(("cargo".into(), snapshot.tree[0].usage));
        snapshot.listeners =
            vec![extilon_procwatch::Listener { port: 8080, host: "localhost".into() }];
        snapshot
    }
}

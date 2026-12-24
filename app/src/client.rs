// SPDX-License-Identifier: GPL-3.0-or-later
//! The window's side of the connection to `extilon-mux`.
//!
//! ```text
//!   extilon-mux --> socket --> reader thread --> copies of the terminals --> window
//!   extilon-mux <-- socket <-- keys, sizes and commands <------------------- window
//! ```
//!
//! The daemon decides everything: which tabs and panes there are, and which of
//! them has the focus. The window only asks for changes, and shows what it is
//! told. Nothing here knows about Qt.

use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use std::{env, thread};

use extilon_config::{Config, FetchShow};
use extilon_core::terminal::{Patch, Terminal};
use extilon_layout::Layout;
use extilon_procwatch::{Listener, Snapshot, Usage};
use extilon_proto::{
    ConnectError, Connection, Named, PaneId, PaneSize, Session, Settings, Start, Target, ToDaemon,
    ToWindow, encode,
};
use extilon_render::SharedTerminal;

use crate::fetch::Fetch;
use crate::settings;

/// Size of a copy before the first update, the same as in the daemon.
const FIRST_SIZE: (usize, usize) = (24, 80);
/// How long the daemon may take to start.
const PATIENCE: Duration = Duration::from_secs(5);

/// The connection of this process. A process has one window.
pub(crate) fn client() -> &'static Client {
    static CLIENT: LazyLock<Client> = LazyLock::new(Client::default);
    &CLIENT
}

type Waker = Box<dyn Fn() + Send>;

/// Tells the window that something changed.
///
/// Output can arrive thousands of times per frame. Only the first change since
/// the window last looked sends a message; the others are covered by it.
#[derive(Default)]
struct Bell {
    ringing: AtomicBool,
    waker: Mutex<Option<Waker>>,
}

impl Bell {
    fn ring(&self) {
        if !self.ringing.swap(true, Ordering::AcqRel)
            && let Some(wake) = &*lock(&self.waker)
        {
            wake();
        }
    }

    /// Calls `wake` from another thread for every ring from now on.
    fn set_waker(&self, wake: impl Fn() + Send + 'static) {
        *lock(&self.waker) = Some(Box::new(wake));
        // Changes from before now have rung a bell that nobody heard.
        self.answer();
        self.ring();
    }

    /// Has to come before looking at what changed, so that a change after that
    /// rings again.
    fn answer(&self) {
        self.ringing.store(false, Ordering::Release);
    }
}

/// The way to the daemon. Without a connection, messages are dropped.
#[derive(Default)]
struct Sender(Mutex<Option<UnixStream>>);

impl Sender {
    fn send(&self, message: &ToDaemon) {
        // shortcut: this waits if the daemon does not read for a long time,
        // which it always does. A queue would be needed if it ever ran elsewhere.
        if let Some(stream) = &mut *lock(&self.0) {
            // Fails if the daemon is gone. The reader thread reports that.
            let _ = stream.write_all(&encode(message));
        }
    }
}

/// Something that happens once, unlike the state that can be looked up.
#[derive(Debug, PartialEq)]
pub(crate) enum Event {
    /// A program put this into the clipboard.
    Copy(String),
    /// Something was not closed, because that would interrupt `reason`.
    Risky { target: Target, reason: String },
    /// Something did not work.
    Failed(String),
    /// The session has ended, and with it the reason for this window.
    Ended,
    /// There is no connection (any more).
    Lost(String),
}

/// What a tab shows about its panes.
#[derive(Debug, PartialEq)]
pub(crate) struct TabSummary {
    pub title: String,
    /// What the programs in the foreground use together.
    pub usage: Option<Usage>,
    pub listeners: Vec<Listener>,
    /// Whether anything runs as root.
    pub root: bool,
    /// Whether any pane is paused.
    pub paused: bool,
    pub focus: PaneId,
}

#[derive(Default)]
struct State {
    session: Option<Session>,
    panes: BTreeMap<PaneId, Arc<Pane>>,
    events: Vec<Event>,
}

/// The connection and everything known through it.
#[derive(Default)]
pub(crate) struct Client {
    sender: Arc<Sender>,
    state: Mutex<State>,
    bell: Bell,
}

impl Client {
    /// Attaches to a session and follows it until the connection ends. If the
    /// daemon does not run, it is started.
    pub(crate) fn run(&self, wanted: Named, start: Layout<Start>) {
        let connected = extilon_proto::path().map_err(ConnectError::Io);
        if let Err(error) =
            connected.and_then(|path| connect(&path)).and_then(|c| self.follow(c, wanted, start))
        {
            self.report(Event::Lost(error.to_string()));
        }
    }

    fn follow(
        &self,
        mut connection: Connection,
        session: Named,
        start: Layout<Start>,
    ) -> Result<(), ConnectError> {
        connection.send(&ToDaemon::Settings(daemon_settings(&settings::current())))?;
        connection.send(&ToDaemon::Attach { session, start, env: environment() })?;
        *lock(&self.sender.0) = Some(connection.sender()?);
        loop {
            match connection.receive() {
                Ok(ToWindow::Ended) => {
                    self.report(Event::Ended);
                    return Ok(());
                }
                Ok(message) => self.handle(message),
                Err(error) => {
                    *lock(&self.sender.0) = None;
                    let text = format!("lost the connection to extilon-mux: {error}");
                    return Err(ConnectError::Io(io::Error::other(text)));
                }
            }
        }
    }

    fn handle(&self, message: ToWindow) {
        match message {
            ToWindow::Session(session) => self.set_session(session),
            ToWindow::Update { pane, update } => {
                let Some(pane) = self.pane(pane) else { return };
                // The title is also on the tab.
                let on_tab = update.state.is_some();
                pane.terminal().apply(update);
                pane.bell.ring();
                if on_tab {
                    self.bell.ring();
                }
            }
            ToWindow::Processes { pane, snapshot } => {
                let Some(pane) = self.pane(pane) else { return };
                *lock(&pane.snapshot) = snapshot;
                pane.bell.ring();
                self.bell.ring();
            }
            ToWindow::Opened { pane, new_session } => {
                let config = settings::current();
                let wanted = match config.fetch.show {
                    FetchShow::FirstTab => new_session,
                    FetchShow::EveryTab => true,
                    FetchShow::Never => false,
                };
                if let Some(pane) = self.pane(pane).filter(|_| wanted) {
                    pane.show_fetch(config);
                }
            }
            ToWindow::Copy(text) => self.report(Event::Copy(text)),
            ToWindow::Risky { target, reason } => self.report(Event::Risky { target, reason }),
            ToWindow::Failed(text) => self.report(Event::Failed(text)),
            // Only the command line asks for the first, and the second was
            // handled before.
            ToWindow::Sessions(_) | ToWindow::Ended => {}
        }
    }

    /// Takes over the tabs, and makes room for the copies of new panes.
    fn set_session(&self, session: Session) {
        let mut state = lock(&self.state);
        let ids = session.tabs.iter().flat_map(|tab| tab.layout.panes());
        let mut before = std::mem::take(&mut state.panes);
        let keep = |id: &PaneId| {
            let pane = before.remove(id).unwrap_or_else(|| Pane::new(*id, &self.sender));
            pane.set_paused(session.paused.contains(id));
            (*id, pane)
        };
        state.panes = ids.map(keep).collect();
        state.session = Some(session);
        drop(state);
        self.bell.ring();
    }

    fn report(&self, event: Event) {
        lock(&self.state).events.push(event);
        self.bell.ring();
    }

    // --- For the window -------------------------------------------------------

    /// Calls `wake` from another thread whenever something changed apart from
    /// the content of a pane. The window then has to call [`Self::answer`].
    pub(crate) fn set_waker(&self, wake: impl Fn() + Send + 'static) {
        self.bell.set_waker(wake);
    }

    /// Takes the events that happened since the last call.
    pub(crate) fn answer(&self) -> Vec<Event> {
        self.bell.answer();
        std::mem::take(&mut lock(&self.state).events)
    }

    pub(crate) fn send(&self, message: &ToDaemon) {
        self.sender.send(message);
    }

    /// Tells the daemon about changed settings.
    pub(crate) fn configure(&self, config: &Config) {
        self.send(&ToDaemon::Settings(daemon_settings(config)));
    }

    pub(crate) fn pane(&self, id: PaneId) -> Option<Arc<Pane>> {
        lock(&self.state).panes.get(&id).cloned()
    }

    /// The attached session, or `None` before the daemon has answered.
    pub(crate) fn session(&self) -> Option<Session> {
        lock(&self.state).session.clone()
    }

    /// What to show in the tab bar, from left to right.
    pub(crate) fn tabs(&self) -> Vec<TabSummary> {
        let state = lock(&self.state);
        let tabs = state.session.iter().flat_map(|session| &session.tabs);
        tabs.map(|tab| {
            let panes = tab.layout.panes().into_iter().filter_map(|id| state.panes.get(id));
            summarize(tab.focus, panes)
        })
        .collect()
    }
}

fn summarize<'a>(focus: PaneId, panes: impl Iterator<Item = &'a Arc<Pane>>) -> TabSummary {
    let mut summary = TabSummary {
        title: String::new(),
        usage: None,
        listeners: Vec::new(),
        root: false,
        paused: false,
        focus,
    };
    for pane in panes {
        if pane.id == focus {
            summary.title = pane.name();
        }
        let snapshot = lock(&pane.snapshot);
        if let Some((_, usage)) = snapshot.foreground {
            let sum = summary.usage.get_or_insert_default();
            sum.cpu += usage.cpu;
            sum.memory += usage.memory;
        }
        summary.listeners.extend(snapshot.listeners.iter().cloned());
        summary.root |= snapshot.root;
        summary.paused |= pane.is_paused();
    }
    summary
}

/// The copy of a pane.
pub(crate) struct Pane {
    id: PaneId,
    terminal: SharedTerminal,
    sender: Arc<Sender>,
    bell: Bell,
    snapshot: Mutex<Snapshot>,
    paused: AtomicBool,
    /// The size that the daemon knows about.
    size: Mutex<Option<PaneSize>>,
}

impl Pane {
    fn new(id: PaneId, sender: &Arc<Sender>) -> Arc<Self> {
        Arc::new(Self {
            id,
            terminal: Arc::new(Mutex::new(Terminal::new(FIRST_SIZE.0, FIRST_SIZE.1, 0))),
            sender: Arc::clone(sender),
            bell: Bell::default(),
            snapshot: Mutex::default(),
            paused: AtomicBool::new(false),
            size: Mutex::new(None),
        })
    }

    /// Calls `wake` from another thread whenever there is something new. The
    /// window then has to call [`Self::answer`].
    pub(crate) fn set_waker(&self, wake: impl Fn() + Send + 'static) {
        self.bell.set_waker(wake);
    }

    pub(crate) fn answer(&self) {
        self.bell.answer();
    }

    /// The terminal, locked. Keep it only briefly, because output waits.
    pub(crate) fn terminal(&self) -> MutexGuard<'_, Terminal> {
        lock(&self.terminal)
    }

    pub(crate) fn shared_terminal(&self) -> SharedTerminal {
        Arc::clone(&self.terminal)
    }

    /// The title that the program chose, or its name.
    pub(crate) fn name(&self) -> String {
        let title = self.terminal().title().to_owned();
        let program = || Some(lock(&self.snapshot).foreground.as_ref()?.0.clone());
        Some(title).filter(|title| !title.is_empty()).or_else(program).unwrap_or("Shell".into())
    }

    /// The processes, as of the last measurement.
    pub(crate) fn snapshot(&self) -> MutexGuard<'_, Snapshot> {
        lock(&self.snapshot)
    }

    /// Sends bytes to the program.
    pub(crate) fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.sender.send(&ToDaemon::Input { pane: self.id, bytes });
        }
    }

    /// Tells the daemon how large the pane is in this window.
    pub(crate) fn resize(&self, rows: usize, cols: usize, cell: (u32, u32)) {
        let limit = |n: usize| u16::try_from(n).unwrap_or(u16::MAX).max(1);
        let cell = (limit(cell.0 as usize), limit(cell.1 as usize));
        let size = PaneSize { rows: limit(rows), cols: limit(cols), cell };
        if lock(&self.size).replace(size) != Some(size) {
            self.sender.send(&ToDaemon::Resize { pane: self.id, size });
        }
    }

    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    fn set_paused(&self, paused: bool) {
        if self.paused.swap(paused, Ordering::Relaxed) != paused {
            self.bell.ring();
        }
    }

    pub(crate) fn toggle_pause(&self) {
        self.sender.send(&ToDaemon::SetPaused { pane: self.id, paused: !self.is_paused() });
    }

    /// Writes the fetch above the prompt, once it is ready. The shell does not
    /// wait for it.
    pub(crate) fn show_fetch(self: Arc<Self>, config: Arc<Config>) {
        thread::spawn(move || {
            let fetch = Fetch::gather(&config);
            let rows = fetch.rows(self.terminal().cols());
            self.sender.send(&ToDaemon::Insert { pane: self.id, rows: Patch::from_rows(&rows) });
        });
    }
}

fn daemon_settings(config: &Config) -> Settings {
    Settings {
        palette: Box::new(config.theme.palette.clone()),
        cursor: config.cursor,
        scrollback: config.scrollback,
        guard: config.guard.clone(),
    }
}

/// The environment for new shells. They should get that of the window, because
/// the daemon may have been started in another login.
fn environment() -> Vec<(String, String)> {
    let text = |(name, value): (std::ffi::OsString, std::ffi::OsString)| {
        Some((name.into_string().ok()?, value.into_string().ok()?))
    };
    env::vars_os().filter_map(text).collect()
}

/// A shell in the directory where Extilon was started.
pub(crate) fn plain_shell() -> Layout<Start> {
    let cwd = env::current_dir().ok().and_then(|dir| dir.into_os_string().into_string().ok());
    Layout::Pane(Start { cwd, command: None })
}

/// Connects to the daemon, and starts it if necessary.
pub(crate) fn connect(socket: &Path) -> Result<Connection, ConnectError> {
    let begin = Instant::now();
    let mut daemon: Option<Child> = None;
    loop {
        match Connection::open(socket) {
            Err(ConnectError::NotRunning) if begin.elapsed() < PATIENCE => {}
            result => return result,
        }
        // It also ends without an error if an older one was still about to
        // end. Then it is worth another try.
        let ended = daemon.as_mut().map(|daemon| daemon.try_wait());
        match ended {
            Some(Ok(None)) => {}
            Some(Ok(Some(status))) if !status.success() => {
                let mut text = String::new();
                let output = daemon.as_mut().and_then(|daemon| daemon.stderr.as_mut());
                let _ = output.map(|output| output.read_to_string(&mut text));
                return Err(ConnectError::Io(io::Error::other(text.trim().to_owned())));
            }
            _ => daemon = Some(start_daemon()?),
        }
        thread::sleep(Duration::from_millis(1));
    }
}

fn start_daemon() -> Result<Child, ConnectError> {
    // The one that was built or installed together with this program.
    let beside = env::current_exe().ok().map(|exe| exe.with_file_name("extilon-mux"));
    let program = beside.filter(|path| path.is_file()).unwrap_or(PathBuf::from("extilon-mux"));
    let child = Command::new(&program)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        // Not the terminal that Extilon was started from: the daemon would keep
        // that open for as long as it runs.
        .stderr(Stdio::piped())
        .spawn();
    child.map_err(|error| {
        let text = format!("{} does not start: {error}", program.display());
        ConnectError::Io(io::Error::other(text))
    })
}

/// Locks a mutex. If another thread panicked while holding it, the terminal
/// may show something odd, but closing the window would be worse.
fn lock<T: ?Sized>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(mut ready: impl FnMut() -> bool) -> bool {
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if ready() {
                return true;
            }
            thread::sleep(Duration::from_millis(5));
        }
        false
    }

    /// A client of a real daemon with a plain shell.
    fn start(name: &str) -> (Arc<Client>, Arc<Pane>) {
        let dir = env::temp_dir().join(format!("extilon-client-{name}-{}", std::process::id()));
        let socket = dir.join("mux.sock");
        let server = extilon_mux::Server::bind(&socket).expect("binds").expect("the only one");
        thread::spawn(|| server.run());
        let connection = connect(&socket).expect("the daemon listens");
        std::fs::remove_dir_all(dir).expect("the connection does not need it any more");

        let client = Arc::new(Client::default());
        let reader = Arc::clone(&client);
        let shell = Start { cwd: Some("/".into()), command: Some("exec /bin/sh".into()) };
        thread::spawn(move || reader.follow(connection, Named::Any, Layout::Pane(shell)));
        assert!(wait_for(|| client.session().is_some()));
        let pane = client.session().and_then(|session| client.pane(session.tabs[0].focus));
        (client, pane.expect("a session has a pane"))
    }

    fn screen(pane: &Pane) -> String {
        let terminal = pane.terminal();
        let mut text = String::new();
        for row in 0..terminal.rows() {
            terminal.grid().row(row).cells.iter().for_each(|cell| cell.push_text(&mut text));
        }
        text
    }

    #[test]
    fn the_copy_of_a_pane_follows_the_shell() {
        let (client, pane) = start("follow");
        let (sender, woken) = std::sync::mpsc::channel();
        pane.set_waker(move || {
            let _ = sender.send(());
        });
        pane.resize(30, 100, (10, 20));
        // The sum keeps the typed command itself from matching.
        pane.write(b"echo $((40+2))-$(stty size | tr ' ' x)\n".to_vec());
        assert!(wait_for(|| screen(&pane).contains("42-30x100")), "{}", screen(&pane));
        assert!(woken.try_recv().is_ok());

        // The new session showed the fetch, which is the default.
        assert!(wait_for(|| screen(&pane).contains("Kernel")), "{}", screen(&pane));
        pane.write(b"printf '\\033]2;my title\\007'\n".to_vec());
        assert!(wait_for(|| client.tabs()[0].title == "my title"));

        pane.toggle_pause();
        assert!(wait_for(|| client.tabs()[0].paused));
        pane.toggle_pause();
        assert!(wait_for(|| !client.tabs()[0].paused));

        client.send(&ToDaemon::Close { target: Target::Session("1".into()), anyway: true });
        assert!(wait_for(|| client.answer().contains(&Event::Ended)));
    }

    #[test]
    fn a_tab_sums_up_its_panes() {
        let sender = Arc::default();
        let pane = |id, cpu, root| {
            let pane = Pane::new(PaneId(id), &sender);
            *pane.snapshot() = Snapshot {
                foreground: Some((format!("program{id}"), Usage { cpu, memory: 100 })),
                listeners: vec![Listener { host: "localhost".into(), port: 3000 + id as u16 }],
                root,
                ..Snapshot::default()
            };
            pane
        };
        let panes = [pane(1, 10.0, false), pane(2, 5.0, true), Pane::new(PaneId(3), &sender)];
        let tab = summarize(PaneId(2), panes.iter());
        assert_eq!((tab.title.as_str(), tab.root, tab.paused), ("program2", true, false));
        assert_eq!(tab.usage, Some(Usage { cpu: 15.0, memory: 200 }));
        assert_eq!(tab.listeners.len(), 2);
    }
}

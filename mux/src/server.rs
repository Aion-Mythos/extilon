// SPDX-License-Identifier: GPL-3.0-or-later
//! The loop that everything runs in, and what the windows can ask for.

use std::collections::{BTreeMap, BTreeSet};
use std::convert::Infallible;
use std::fs::{self, DirBuilder, File, Permissions, TryLockError};
use std::io;
use std::os::fd::AsFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{SocketAddr, UnixListener};
use std::path::{Path, PathBuf};
use std::process::Child;
use std::time::{Duration, Instant};

use extilon_core::terminal::Event;
use extilon_layout::{Axis, Layout};
use extilon_proto::saved::{self, Saved};
use extilon_proto::{
    Adopted, Named, PaneId, PaneSize, Session as State, SessionInfo, Settings, Start, Tab, TabId,
    Target, ToDaemon, ToWindow, abstract_name, is_same_user,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::client::{Client, ClientId};
use crate::pane::{FIRST_SIZE, Pane};
use crate::session::{Session, TabExt, free_name};
use crate::worker::{Job, Worker};

const BUFFER: usize = 64 * 1024;
/// How long to wait for the window that has started the daemon.
const PATIENCE: Duration = Duration::from_secs(10);
/// How often the saved sessions are written at most, and at least while there
/// are any, because shells change their directories without telling.
const SAVE_SOON: Duration = Duration::from_secs(2);
const SAVE_ANYWAY: Duration = Duration::from_secs(30);

/// What an event is about.
#[derive(Clone, Copy)]
enum Source {
    Listener,
    Worker,
    Pane(PaneId),
    Client(ClientId),
}

/// The daemon.
pub struct Server {
    listener: UnixListener,
    socket: PathBuf,
    /// Held locked for as long as the daemon runs. A window that keeps its
    /// shells to itself listens on an abstract socket and needs none.
    _lock: Option<File>,
    /// Sessions that were saved and are not running now, and the file they are
    /// saved in. A window's own server saves nothing.
    remembered: Option<Vec<Saved>>,
    saved_file: Option<PathBuf>,
    /// When the saved sessions were last written, and whether they changed.
    saved_at: Instant,
    unsaved: bool,
    worker: Worker,
    clients: BTreeMap<ClientId, Client>,
    sessions: Vec<Session>,
    panes: BTreeMap<PaneId, Pane>,
    /// The configuration of the window that sent one last.
    settings: Option<Settings>,
    /// Sessions whose windows have to hear about a change.
    changed: BTreeSet<String>,
    last_id: u32,
    /// Counts the times that a session was left by its last window.
    departures: u64,
    started: Instant,
    buffer: Vec<u8>,
}

impl Server {
    /// Starts to listen at `socket`, or gives `None` if another daemon does.
    ///
    /// # Errors
    ///
    /// Fails if the directory of the socket cannot be used.
    pub fn bind(socket: &Path) -> io::Result<Option<Self>> {
        if let Some(name) = abstract_name(socket) {
            let listener = UnixListener::bind_addr(&SocketAddr::from_abstract_name(name)?)?;
            return Self::listen(listener, socket, None, None).map(Some);
        }
        let dir = socket.parent().ok_or(io::ErrorKind::InvalidInput)?;
        DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
        // Fails if the directory belongs to somebody else, which is good.
        fs::set_permissions(dir, Permissions::from_mode(0o700))?;

        // A daemon that was killed leaves its socket behind. The lock tells
        // whether there is still one, because the kernel always releases it.
        let lock = File::create(socket.with_extension("lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error),
        }
        match fs::remove_file(socket) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let listener = UnixListener::bind(socket)?;
        fs::set_permissions(socket, Permissions::from_mode(0o600))?;
        let file = saved::file_for(socket).ok();
        let remembered = file.as_deref().map(saved::load);
        let mut server = Self::listen(listener, socket, Some(lock), remembered)?;
        server.saved_file = file;
        Ok(Some(server))
    }

    /// Listens on an abstract socket named after this process, for the shells
    /// of one window that are not kept. Gives the name to connect to.
    ///
    /// # Errors
    ///
    /// Fails if the name is taken, which only another server of this process
    /// can do.
    pub fn bind_private() -> io::Result<(Self, PathBuf)> {
        static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let count = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let name = PathBuf::from(format!("@extilon/window-{}-{count}", std::process::id()));
        let server = Self::bind(&name)?.ok_or(io::ErrorKind::AddrInUse)?;
        Ok((server, name))
    }

    fn listen(
        listener: UnixListener,
        socket: &Path,
        lock: Option<File>,
        remembered: Option<Vec<Saved>>,
    ) -> io::Result<Self> {
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            socket: socket.to_owned(),
            _lock: lock,
            remembered,
            saved_file: None,
            saved_at: Instant::now(),
            unsaved: false,
            worker: Worker::start()?,
            clients: BTreeMap::new(),
            sessions: Vec::new(),
            panes: BTreeMap::new(),
            settings: None,
            changed: BTreeSet::new(),
            last_id: 0,
            departures: 0,
            started: Instant::now(),
            buffer: vec![0; BUFFER],
        })
    }

    /// Runs until the last session has ended.
    ///
    /// # Errors
    ///
    /// Fails only if the kernel refuses to wait for events.
    pub fn run(mut self) -> io::Result<()> {
        let mut had_client = false;
        loop {
            let timeout = self.send_updates();
            self.flush_clients();
            had_client |= !self.clients.is_empty();
            let waited = had_client || self.started.elapsed() > PATIENCE;
            if waited && self.sessions.is_empty() && self.clients.is_empty() {
                self.save();
                if self._lock.is_none() {
                    return Ok(());
                }
                // While the lock is held, no other daemon can have a socket
                // here that this would take away.
                return fs::remove_file(&self.socket);
            }
            let timeout = self.save_now_or_later(timeout);
            for (source, flags) in self.wait(timeout)? {
                self.handle_event(source, flags);
            }
        }
    }

    /// Waits until something happens, or until `timeout`.
    fn wait(&self, timeout: Option<Duration>) -> io::Result<Vec<(Source, PollFlags)>> {
        let flags = |unsent| if unsent { PollFlags::IN | PollFlags::OUT } else { PollFlags::IN };
        let mut sources = vec![Source::Listener, Source::Worker];
        let mut fds = vec![
            PollFd::new(&self.listener, PollFlags::IN),
            PollFd::from_borrowed_fd(self.worker.wake_fd(), PollFlags::IN),
        ];
        for (id, pane) in &self.panes {
            sources.push(Source::Pane(*id));
            fds.push(PollFd::from_borrowed_fd(pane.pty().master(), flags(pane.has_unsent())));
        }
        for (id, client) in &self.clients {
            sources.push(Source::Client(*id));
            fds.push(PollFd::from_borrowed_fd(client.stream().as_fd(), flags(client.has_unsent())));
        }
        // Before the first session, wake up now and then to see whether anybody
        // has come at all.
        let timeout = timeout.or(self.sessions.is_empty().then_some(PATIENCE));
        let timeout = timeout.map(|time| Timespec {
            tv_sec: time.as_secs().cast_signed(),
            tv_nsec: time.subsec_nanos().into(),
        });
        match poll(&mut fds, timeout.as_ref()) {
            Ok(_) | Err(rustix::io::Errno::INTR) => {}
            Err(error) => return Err(error.into()),
        }
        let happened = sources.into_iter().zip(fds.iter().map(PollFd::revents));
        Ok(happened.filter(|(_, flags)| !flags.is_empty()).collect())
    }

    fn handle_event(&mut self, source: Source, flags: PollFlags) {
        match source {
            Source::Listener => self.accept(),
            Source::Worker => {
                for (client, pane, snapshot) in self.worker.take_results() {
                    self.send(client, &ToWindow::Processes { pane, snapshot });
                }
            }
            Source::Pane(id) => {
                let Some(pane) = self.panes.get_mut(&id) else { return };
                if flags.contains(PollFlags::OUT) {
                    pane.flush();
                }
                if flags != PollFlags::OUT {
                    self.read_pane(id);
                }
            }
            Source::Client(id) => {
                if flags != PollFlags::OUT {
                    self.read_client(id);
                }
            }
        }
    }

    // --- Windows --------------------------------------------------------------

    fn accept(&mut self) {
        while let Ok((stream, _)) = self.listener.accept() {
            if !is_same_user(&stream) {
                continue;
            }
            if let Ok(client) = Client::new(stream) {
                let id = ClientId(self.new_id());
                self.clients.insert(id, client);
            }
        }
    }

    fn read_client(&mut self, id: ClientId) {
        let Some(client) = self.clients.get_mut(&id) else { return };
        match client.receive(&mut self.buffer) {
            Ok(messages) => messages.into_iter().for_each(|message| self.obey(id, message)),
            Err(_) => self.drop_client(id),
        }
    }

    fn drop_client(&mut self, id: ClientId) {
        self.detach(id);
        self.clients.remove(&id);
    }

    /// Takes a window away from its session, which keeps running.
    fn detach(&mut self, id: ClientId) {
        let Some(name) = self.clients.get_mut(&id).and_then(|client| client.session.take()) else {
            return;
        };
        for pane in self.panes.values_mut() {
            pane.forget(id);
        }
        if self.windows(&name) == 0
            && let Some(session) = self.sessions.iter_mut().find(|s| s.state.name == name)
        {
            self.departures += 1;
            session.left = self.departures;
        }
    }

    /// Number of windows that show a session.
    fn windows(&self, name: &str) -> usize {
        self.clients.values().filter(|client| client.session.as_deref() == Some(name)).count()
    }

    fn send(&mut self, id: ClientId, message: &ToWindow) {
        if let Some(client) = self.clients.get_mut(&id) {
            client.send(message);
        }
    }

    /// The windows that show a session.
    fn viewers(&mut self, name: &str) -> impl Iterator<Item = &mut Client> {
        self.clients.values_mut().filter(move |client| client.session.as_deref() == Some(name))
    }

    /// Brings all windows up to date. Returns when to do so again at the latest.
    fn send_updates(&mut self) -> Option<Duration> {
        self.unsaved |= !self.changed.is_empty();
        for name in std::mem::take(&mut self.changed) {
            let Some(session) = self.sessions.iter_mut().find(|s| s.state.name == name) else {
                continue;
            };
            let paused = |pane: &PaneId| self.panes.get(pane).is_some_and(Pane::is_paused);
            session.state.paused = session.panes().into_iter().filter(paused).collect();
            let message = ToWindow::Session(session.state.clone());
            self.viewers(&name).for_each(|client| client.send(&message));
        }
        let mut next: Option<Duration> = None;
        for client in self.clients.values_mut() {
            // A message about the session must not hold up what is typed.
            if client.flush().is_err() {
                continue;
            }
            for id in client.changed_panes() {
                let Some(pane) = self.panes.get(&id) else { continue };
                if let Some(wait) = client.update(id, pane.terminal()) {
                    next = Some(next.map_or(wait, |next| next.min(wait)));
                }
            }
        }
        next
    }

    fn flush_clients(&mut self) {
        let done =
            |client: &mut Client| client.flush().is_err() || client.closing && !client.has_unsent();
        let clients = self.clients.iter_mut();
        let gone: Vec<_> = clients.filter_map(|(id, c)| done(c).then_some(*id)).collect();
        gone.into_iter().for_each(|id| self.drop_client(id));
    }

    // --- Panes ----------------------------------------------------------------

    fn new_id(&mut self) -> u32 {
        self.last_id += 1;
        self.last_id
    }

    fn read_pane(&mut self, id: PaneId) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let open = pane.read(&mut self.buffer);
        let events = pane.take_events();
        let Some(name) = self.session_of(id).map(|session| session.state.name.clone()) else {
            return;
        };
        for client in self.viewers(&name) {
            client.mark(id);
            for event in &events {
                // A title is part of every update, and nothing shows a bell.
                if let Event::Copy(text) = event {
                    client.send(&ToWindow::Copy(text.clone()));
                }
            }
        }
        if !open {
            self.remove_pane(id);
        }
    }

    fn session_of(&mut self, pane: PaneId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|session| session.panes().contains(&pane))
    }

    /// Ends a pane, and whatever is empty without it.
    fn remove_pane(&mut self, id: PaneId) {
        // Dropping it hangs up its shell.
        self.panes.remove(&id);
        self.clients.values_mut().for_each(|client| client.forget(id));
        let Some(session) = self.session_of(id) else { return };
        let name = session.state.name.clone();
        if session.remove(id) {
            self.changed.insert(name);
            return;
        }
        self.sessions.retain(|session| session.state.name != name);
        self.unsaved = true;
        for client in self.viewers(&name) {
            client.send(&ToWindow::Ended);
            client.session = None;
            client.closing = true;
        }
    }

    /// Starts everything in a layout, or nothing if one of them fails.
    fn start_tab(
        &mut self,
        layout: Layout<Start>,
        cwd: Option<&Path>,
        env: &[(String, String)],
        size: PaneSize,
    ) -> io::Result<Tab> {
        let mut started = Vec::new();
        let layout = layout.try_map(&mut |start| {
            let id = PaneId(self.new_id());
            started.push((id, self.start_pane(&start, cwd, env, size)?));
            io::Result::Ok(id)
        })?;
        let focus = started[0].0;
        self.panes.extend(started);
        Ok(Tab { id: TabId(self.new_id()), layout, focus, zoomed: false })
    }

    fn start_pane(
        &self,
        start: &Start,
        cwd: Option<&Path>,
        env: &[(String, String)],
        size: PaneSize,
    ) -> io::Result<Pane> {
        let settings = self.settings.as_ref();
        let settings = settings.ok_or_else(|| io::Error::other("no settings were sent"))?;
        Pane::start(start, cwd.map(Path::to_owned), env, settings, size)
    }

    // --- What windows ask for -------------------------------------------------

    fn obey(&mut self, client: ClientId, message: ToDaemon) {
        match message {
            ToDaemon::Settings(settings) => self.configure(settings),
            ToDaemon::Attach { session, start, env } => self.attach(client, session, start, env),
            ToDaemon::List => self.list(client),
            ToDaemon::NewTab { session, layout } => self.new_tab(client, session, layout),
            ToDaemon::Split { pane, axis } => self.split(client, pane, axis),
            ToDaemon::Close { target, anyway } => self.close(client, target, anyway),
            ToDaemon::Measure(panes) => self.measure(client, &panes),
            ToDaemon::SetPaused { pane, paused } => self.set_paused(client, pane, paused),
            ToDaemon::Keep { to } => {
                if let Err(error) = self.hand_over(client, Path::new(&to)) {
                    let text = format!("cannot keep this session: {error}");
                    self.send(client, &ToWindow::Failed(text));
                }
            }
            ToDaemon::Adopt { session, env, panes } => {
                let result = self.adopt(client, session, env, panes);
                let answer = match result {
                    Ok(name) => ToWindow::Adopted { name },
                    Err(error) => {
                        ToWindow::Failed(format!("cannot take over the session: {error}"))
                    }
                };
                self.send(client, &answer);
            }
            ToDaemon::Input { pane, bytes } => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.write(&bytes);
                }
            }
            ToDaemon::Resize { pane, size } => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.set_size(client, size);
                }
                self.mark(pane);
            }
            ToDaemon::Insert { pane, rows } => {
                if let Some(pane) = self.panes.get_mut(&pane) {
                    pane.insert(rows);
                }
                self.mark(pane);
            }
            ToDaemon::SelectTab(tab) => self.change(client, |session| session.select(tab)),
            ToDaemon::Focus(pane) => self.change(client, |session| {
                if let Some(tab) = session.tab_of(pane) {
                    tab.focus = pane;
                }
            }),
            ToDaemon::FocusTowards(direction) => {
                self.change_tab(client, |tab| tab.focus_towards(direction));
            }
            ToDaemon::Grow(direction) => {
                self.change_tab(client, |tab| tab.layout.grow(tab.focus, direction));
            }
            ToDaemon::ToggleZoom => self.change_tab(client, TabExt::toggle_zoom),
            ToDaemon::SetRatio { tab, divider, ratio } => self.change(client, |session| {
                if let Some(tab) = session.tab_mut(tab) {
                    tab.layout.set_ratio(divider, ratio);
                }
            }),
        }
    }

    /// Changes the session of a window, and tells all of its windows.
    fn change(&mut self, client: ClientId, change: impl FnOnce(&mut Session)) {
        let name = self.clients.get(&client).and_then(|client| client.session.clone());
        let Some(name) = name else { return };
        if let Some(session) = self.sessions.iter_mut().find(|s| s.state.name == name) {
            change(session);
            self.changed.insert(name);
        }
    }

    /// Changes the tab in front.
    fn change_tab(&mut self, client: ClientId, change: impl FnOnce(&mut Tab)) {
        self.change(client, |session| {
            if let Some(tab) = session.current_mut() {
                change(tab);
            }
        });
    }

    /// Notes that a pane looks different now.
    fn mark(&mut self, pane: PaneId) {
        if let Some(name) = self.session_of(pane).map(|session| session.state.name.clone()) {
            self.viewers(&name).for_each(|client| client.mark(pane));
        }
    }

    fn configure(&mut self, settings: Settings) {
        if self.settings.as_ref() == Some(&settings) {
            return;
        }
        for (id, pane) in &mut self.panes {
            pane.configure(&settings);
            self.clients.values_mut().filter(|c| c.session.is_some()).for_each(|c| c.mark(*id));
        }
        self.settings = Some(settings);
    }

    fn attach(
        &mut self,
        client: ClientId,
        wanted: Named,
        start: Layout<Start>,
        env: Vec<(String, String)>,
    ) {
        self.detach(client);
        let name = match wanted {
            Named::Name(name) if name.trim().is_empty() || name.contains(char::is_control) => {
                self.send(client, &ToWindow::Failed("a session needs a name".into()));
                return;
            }
            Named::Name(name) => name,
            Named::New => free_name(&self.sessions),
            Named::Any => {
                let free = self.sessions.iter().filter(|s| self.windows(&s.state.name) == 0);
                let last = free.max_by_key(|session| session.left);
                last.map_or_else(|| free_name(&self.sessions), |s| s.state.name.clone())
            }
        };
        let mut opened = None;
        if !self.sessions.iter().any(|session| session.state.name == name) {
            let restored = match self.forget(&name) {
                Some(saved) => self.restore(saved, env),
                None => self.create(&name, start, env),
            };
            match restored {
                Ok(pane) => opened = Some(ToWindow::Opened { pane, new_session: true }),
                Err(error) => {
                    self.send(client, &ToWindow::Failed(format!("cannot start a shell: {error}")));
                    return;
                }
            }
        }
        let Some(session) = self.sessions.iter().find(|s| s.state.name == name) else { return };
        let panes = session.panes();
        if let Some(client) = self.clients.get_mut(&client) {
            client.attach(&name, &panes);
            // Before the updates, so that the window knows what they belong to.
            client.send(&ToWindow::Session(session.state.clone()));
            opened.iter().for_each(|message| client.send(message));
        }
    }

    /// Creates a session. Returns its first pane.
    fn create(
        &mut self,
        name: &str,
        start: Layout<Start>,
        env: Vec<(String, String)>,
    ) -> io::Result<PaneId> {
        let env = self.session_env(name, env);
        let tab = self.start_tab(start, None, &env, FIRST_SIZE)?;
        let pane = tab.focus;
        self.sessions.push(Session::new(name.to_owned(), env, tab));
        Ok(pane)
    }

    /// Tells `extilon layout`, when typed into a pane, where to open the tab.
    fn session_env(&self, name: &str, mut env: Vec<(String, String)>) -> Vec<(String, String)> {
        env.retain(|(variable, _)| variable != "EXTILON_SESSION" && variable != "EXTILON_SOCKET");
        env.push(("EXTILON_SESSION".into(), name.into()));
        if let Some(socket) = self.socket.to_str() {
            env.push(("EXTILON_SOCKET".into(), socket.into()));
        }
        env
    }

    fn list(&mut self, client: ClientId) {
        let info = |session: &Session| SessionInfo {
            name: session.state.name.clone(),
            tabs: session.state.tabs.len(),
            panes: session.panes().len(),
            windows: self.windows(&session.state.name),
            running: true,
        };
        let mut sessions: Vec<_> = self.sessions.iter().map(info).collect();
        let saved = self.remembered.iter().flatten().map(|saved| SessionInfo {
            name: saved.name.clone(),
            tabs: saved.tabs.len(),
            panes: saved.tabs.iter().map(|tab| tab.panes().len()).sum(),
            windows: 0,
            running: false,
        });
        sessions.extend(saved);
        self.send(client, &ToWindow::Sessions(sessions));
    }

    fn new_tab(&mut self, client: ClientId, session: Option<String>, layout: Layout<Start>) {
        let attached = || self.clients.get(&client).and_then(|client| client.session.clone());
        let Some(name) = session.or_else(attached) else { return };
        let Some(session) = self.sessions.iter().find(|s| s.state.name == name) else {
            self.send(client, &ToWindow::Failed(format!("there is no session \"{name}\"")));
            return;
        };
        // The new tab is as large as the one in front, and starts in the same
        // directory.
        let env = session.env.clone();
        let focus = session.focus().and_then(|pane| self.panes.get(&pane));
        let (size, cwd) = focus.map_or((FIRST_SIZE, None), |pane| (pane.size(), pane.cwd()));
        match self.start_tab(layout, cwd.as_deref(), &env, size) {
            Ok(tab) => {
                let (panes, pane) = (tab.layout.panes().into_iter().copied().collect(), tab.focus);
                if let Some(session) = self.sessions.iter_mut().find(|s| s.state.name == name) {
                    session.add_tab(tab);
                }
                self.show(&name, panes);
                self.send(client, &ToWindow::Opened { pane, new_session: false });
            }
            Err(error) => {
                self.send(client, &ToWindow::Failed(format!("cannot open a tab: {error}")));
            }
        }
    }

    /// Lets every window of a session know about new panes.
    fn show(&mut self, name: &str, panes: Vec<PaneId>) {
        for client in self.viewers(name) {
            panes.iter().for_each(|pane| client.mark(*pane));
        }
        self.changed.insert(name.to_owned());
    }

    fn split(&mut self, client: ClientId, pane: PaneId, axis: Axis) {
        let Some(session) = self.session_of(pane) else { return };
        let (name, env) = (session.state.name.clone(), session.env.clone());
        let Some(old) = self.panes.get(&pane) else { return };
        // About right, so that the shell does not have to draw its prompt twice.
        let mut size = old.size();
        match axis {
            Axis::Right => size.cols = (size.cols / 2).max(1),
            Axis::Down => size.rows = (size.rows / 2).max(1),
        }
        let new = PaneId(self.last_id + 1);
        match self.start_pane(&Start::default(), old.cwd().as_deref(), &env, size) {
            Ok(started) => {
                self.last_id = new.0;
                self.panes.insert(new, started);
                if let Some(tab) = self.session_of(pane).and_then(|session| session.tab_of(pane)) {
                    tab.split(pane, axis, new);
                }
                self.show(&name, vec![new]);
            }
            Err(error) => {
                self.send(client, &ToWindow::Failed(format!("cannot start a shell: {error}")));
            }
        }
    }

    fn close(&mut self, client: ClientId, target: Target, anyway: bool) {
        if let Target::Session(name) = &target
            && !self.sessions.iter().any(|s| s.state.name == *name)
            && self.forget(name).is_some()
        {
            self.unsaved = true;
            self.list(client);
            return;
        }
        let session = |name: &str| self.sessions.iter().find(|s| s.state.name == name);
        let panes = match &target {
            Target::Pane(pane) => vec![*pane],
            Target::Tab(tab) => {
                let tabs = self.sessions.iter().flat_map(|session| &session.state.tabs);
                let tab = tabs.into_iter().find(|found| found.id == *tab);
                tab.map(|tab| tab.layout.panes().into_iter().copied().collect()).unwrap_or_default()
            }
            Target::Session(name) => match session(name) {
                Some(session) => session.panes(),
                None => {
                    let text = format!("there is no session \"{name}\"");
                    self.send(client, &ToWindow::Failed(text));
                    return;
                }
            },
        };
        if !anyway && let Some(reason) = self.risk(&panes) {
            self.send(client, &ToWindow::Risky { target, reason });
            return;
        }
        panes.into_iter().for_each(|pane| self.remove_pane(pane));
        if matches!(target, Target::Session(_)) {
            self.list(client);
        }
    }

    /// What closing these panes would interrupt.
    fn risk(&self, panes: &[PaneId]) -> Option<String> {
        let guard = &self.settings.as_ref()?.guard;
        let panes = panes.iter().filter_map(|pane| self.panes.get(pane));
        let risks: Vec<_> = panes.filter_map(|pane| pane.risk(guard)).collect();
        (!risks.is_empty()).then(|| risks.join(", "))
    }

    fn measure(&self, client: ClientId, panes: &[PaneId]) {
        for id in panes {
            if let Some(pane) = self.panes.get(id) {
                let (watcher, foreground) = (pane.watcher(), pane.foreground());
                self.worker.measure(Job { client, pane: *id, watcher, foreground });
            }
        }
    }

    fn set_paused(&mut self, client: ClientId, id: PaneId, paused: bool) {
        let Some(pane) = self.panes.get_mut(&id) else { return };
        let result = if paused {
            pane.pause()
        } else {
            pane.resume();
            Ok(())
        };
        if let Err(error) = result {
            let text = format!("cannot pause this program: {error}");
            self.send(client, &ToWindow::Failed(text));
        }
        if let Some(name) = self.session_of(id).map(|session| session.state.name.clone()) {
            self.changed.insert(name);
        }
    }

    // --- Keeping sessions ---------------------------------------------------

    /// Moves the session of a window to the daemon at `to`, which is started
    /// if it does not run. The shells keep running and notice nothing.
    fn hand_over(&mut self, client: ClientId, to: &Path) -> io::Result<()> {
        let name = self.clients.get(&client).and_then(|client| client.session.clone());
        let name = name.ok_or_else(|| io::Error::other("this window shows no session"))?;
        if to == self.socket {
            return Err(io::Error::other("it is kept already"));
        }
        let settings = self.settings.clone().ok_or_else(|| io::Error::other("no settings"))?;
        let mut daemon = crate::connect(to).map_err(io::Error::other)?;
        let index = self.sessions.iter().position(|s| s.state.name == name);
        let session = self.sessions.remove(index.ok_or(io::ErrorKind::NotFound)?);

        let mut panes = Vec::new();
        let mut masters = Vec::new();
        let mut children = Vec::new();
        for id in session.panes() {
            let Some(pane) = self.panes.remove(&id) else { continue };
            let (pane, master, child) = pane.release(id);
            panes.push(pane);
            masters.push(master);
            children.extend(child);
        }
        // From here on the shells belong to the daemon. This process stays
        // their parent, so it has to wait for them, but must not hang up.
        reap(children);
        let fds: Vec<_> = masters.iter().map(AsFd::as_fd).collect();
        let message = ToDaemon::Adopt { session: session.state, env: session.env, panes };
        daemon.send(&ToDaemon::Settings(settings))?;
        daemon.send_with_fds(&message, &fds)?;
        drop(masters);
        let answer = loop {
            match daemon.receive()? {
                ToWindow::Adopted { name } => break Ok(name),
                ToWindow::Failed(text) => break Err(io::Error::other(text)),
                _ => {}
            }
        };
        let moved = answer
            .map(|session| ToWindow::Moved { socket: to.to_string_lossy().into_owned(), session });
        let message = match moved {
            Ok(message) => message,
            // The shells are gone with the daemon, if it got them at all.
            Err(error) => ToWindow::Failed(format!("cannot keep this session: {error}")),
        };
        for viewer in self.viewers(&name) {
            viewer.send(&message);
            viewer.session = None;
            viewer.closing = true;
        }
        Ok(())
    }

    /// Takes over a session from a window's own server. Returns its name.
    fn adopt(
        &mut self,
        client: ClientId,
        mut state: State,
        env: Vec<(String, String)>,
        panes: Vec<Adopted>,
    ) -> io::Result<String> {
        let settings = self.settings.clone().ok_or_else(|| io::Error::other("no settings"))?;
        let fds = self.clients.get_mut(&client).and_then(|client| client.take_fds(panes.len()));
        let fds = fds.ok_or_else(|| io::Error::other("the shells did not arrive"))?;
        let mut ids = BTreeMap::new();
        let mut adopted: Vec<(PaneId, crate::pane::Pane)> = Vec::new();
        for (pane, master) in panes.into_iter().zip(fds) {
            let id = PaneId(self.new_id());
            ids.insert(pane.id, id);
            adopted.push((id, Pane::adopt(pane, master, &settings)?));
        }
        let mut tabs = BTreeMap::new();
        for tab in &mut state.tabs {
            let id = TabId(self.new_id());
            tabs.insert(tab.id, id);
            tab.id = id;
            let renamed = |pane: PaneId| ids.get(&pane).copied().ok_or(io::ErrorKind::NotFound);
            tab.layout = tab.layout.clone().try_map(&mut |pane| renamed(pane))?;
            tab.focus = renamed(tab.focus)?;
        }
        state.current = tabs.get(&state.current).copied().unwrap_or(state.tabs[0].id);
        state.paused = state.paused.iter().filter_map(|pane| ids.get(pane).copied()).collect();
        let name = if self.is_taken(&state.name) { self.free_name() } else { state.name.clone() };
        state.name = name.clone();
        self.panes.extend(adopted);
        let env = self.session_env(&name, env);
        self.sessions.push(Session { state, env, left: 0 });
        self.unsaved = true;
        Ok(name)
    }

    /// Whether a session runs or is saved under this name.
    fn is_taken(&self, name: &str) -> bool {
        self.sessions.iter().any(|session| session.state.name == name)
            || self.remembered.iter().flatten().any(|saved| saved.name == name)
    }

    fn free_name(&self) -> String {
        (1..).map(|n: u32| n.to_string()).find(|name| !self.is_taken(name)).unwrap_or_default()
    }

    /// Takes a saved session off the list, to start it or to forget it.
    fn forget(&mut self, name: &str) -> Option<Saved> {
        let remembered = self.remembered.as_mut()?;
        let index = remembered.iter().position(|saved| saved.name == name)?;
        Some(remembered.remove(index))
    }

    /// Starts a saved session again. Returns its first pane.
    fn restore(&mut self, saved: Saved, env: Vec<(String, String)>) -> io::Result<PaneId> {
        let mut tabs = saved.tabs.into_iter();
        let first = tabs.next().unwrap_or(Layout::Pane(Start::default()));
        let pane = self.create(&saved.name, first, env)?;
        let Some(index) = self.sessions.iter().position(|s| s.state.name == saved.name) else {
            return Ok(pane);
        };
        let env = self.sessions[index].env.clone();
        let mut ids = vec![self.sessions[index].state.current];
        for layout in tabs {
            // A tab that does not start, maybe because its directory is gone,
            // should not cost the others.
            if let Ok(tab) = self.start_tab(layout, None, &env, FIRST_SIZE) {
                ids.push(tab.id);
                self.sessions[index].add_tab(tab);
            }
        }
        let current = ids.get(saved.current).copied().unwrap_or(ids[0]);
        self.sessions[index].select(current);
        Ok(pane)
    }

    /// The sessions as they can be started again.
    fn saved(&self) -> Vec<Saved> {
        let cwd = |pane: &PaneId| self.panes.get(pane).and_then(Pane::cwd);
        let start = |pane: &PaneId| {
            let cwd = cwd(pane).and_then(|dir| dir.into_os_string().into_string().ok());
            Start { cwd, command: None }
        };
        let saved = self.sessions.iter().map(|session| Saved {
            name: session.state.name.clone(),
            tabs: (session.state.tabs.iter())
                .map(|tab| {
                    tab.layout.clone().try_map(&mut |pane| Ok::<_, Infallible>(start(&pane)))
                })
                .filter_map(Result::ok)
                .collect(),
            current: (session.state.tabs.iter())
                .position(|tab| tab.id == session.state.current)
                .unwrap_or(0),
        });
        saved.chain(self.remembered.iter().flatten().cloned()).collect()
    }

    fn save(&mut self) {
        let Some(file) = self.saved_file.clone() else { return };
        self.saved_at = Instant::now();
        self.unsaved = false;
        // Losing the list after a reboot is not worth stopping the shells for.
        let _ = saved::store(&file, &self.saved());
    }

    /// Writes the saved sessions if it is time. Returns when to wake up for
    /// them at the latest, together with `timeout`.
    fn save_now_or_later(&mut self, timeout: Option<Duration>) -> Option<Duration> {
        if self.saved_file.is_none() {
            return timeout;
        }
        let since = self.saved_at.elapsed();
        let due = if self.unsaved { SAVE_SOON } else { SAVE_ANYWAY };
        if since >= due && (self.unsaved || !self.sessions.is_empty()) {
            self.save();
            return timeout;
        }
        if !self.unsaved && self.sessions.is_empty() {
            return timeout;
        }
        let wait = due.saturating_sub(since);
        Some(timeout.map_or(wait, |timeout| timeout.min(wait)))
    }
}

/// Waits for shells that another process has taken over, so that none of
/// them is left as a zombie.
fn reap(children: Vec<Child>) {
    for mut child in children {
        std::thread::spawn(move || child.wait());
    }
}

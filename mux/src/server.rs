// SPDX-License-Identifier: GPL-3.0-or-later
//! The loop that everything runs in, and what the windows can ask for.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, DirBuilder, File, Permissions, TryLockError};
use std::io;
use std::os::fd::AsFd;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use extilon_core::terminal::Event;
use extilon_layout::{Axis, Layout};
use extilon_proto::{
    Named, PaneId, PaneSize, SessionInfo, Settings, Start, Tab, TabId, Target, ToDaemon, ToWindow,
    is_same_user,
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};

use crate::client::{Client, ClientId};
use crate::pane::{FIRST_SIZE, Pane};
use crate::session::{Session, TabExt, free_name};
use crate::worker::{Job, Worker};

const BUFFER: usize = 64 * 1024;
/// How long to wait for the window that has started the daemon.
const PATIENCE: Duration = Duration::from_secs(10);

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
    /// Held locked for as long as the daemon runs.
    _lock: File,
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
        listener.set_nonblocking(true)?;
        Ok(Some(Self {
            listener,
            socket: socket.to_owned(),
            _lock: lock,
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
        }))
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
                // While the lock is held, no other daemon can have a socket
                // here that this would take away.
                return fs::remove_file(&self.socket);
            }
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
                match event {
                    Event::Bell => client.send(&ToWindow::Bell(id)),
                    Event::Copy(text) => client.send(&ToWindow::Copy(text.clone())),
                    // Part of every update already.
                    Event::Title(_) => {}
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
            match self.create(&name, start, env) {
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
        mut env: Vec<(String, String)>,
    ) -> io::Result<PaneId> {
        // Tells `extilon layout`, when typed into a pane, where to open the tab.
        env.retain(|(variable, _)| variable != "EXTILON_SESSION");
        env.push(("EXTILON_SESSION".into(), name.into()));
        let tab = self.start_tab(start, None, &env, FIRST_SIZE)?;
        let pane = tab.focus;
        self.sessions.push(Session::new(name.to_owned(), env, tab));
        Ok(pane)
    }

    fn list(&mut self, client: ClientId) {
        let info = |session: &Session| SessionInfo {
            name: session.state.name.clone(),
            tabs: session.state.tabs.len(),
            panes: session.panes().len(),
            windows: self.windows(&session.state.name),
        };
        let sessions = ToWindow::Sessions(self.sessions.iter().map(info).collect());
        self.send(client, &sessions);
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
}

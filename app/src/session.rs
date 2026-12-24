// SPDX-License-Identifier: GPL-3.0-or-later
//! One shell with its terminal, and the two threads that keep them connected.
//!
//! ```text
//!   shell --> PTY --> reader thread --> Terminal --> window
//!   shell <-- PTY <-- writer thread <-- channel <--- keys, pastes, replies
//! ```
//!
//! Writing has a thread of its own because it can block: a program that does
//! not read its input must not freeze the window. Nothing here knows about Qt.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use extilon_config::Config;
use extilon_core::terminal::{Event, Terminal};
use extilon_procwatch::{Snapshot, Watcher, risk, stop_order};
use extilon_pty::{Pty, PtySize, default_shell, signal_group};
use extilon_render::SharedTerminal;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::process::Signal;

use crate::fetch::Fetch;
use crate::worker;

/// Size until the window knows better, which is before the shell is ready.
const FIRST_SIZE: PtySize = PtySize { rows: 24, cols: 80, width_px: 0, height_px: 0 };
const READ_BUFFER: usize = 64 * 1024;
/// How long to wait for the rest of a frame that a program has announced.
const SYNC_WAIT: Timespec = Timespec { tv_sec: 0, tv_nsec: 160_000_000 };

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
}

/// A running shell.
pub(crate) struct Session {
    pty: Pty,
    terminal: SharedTerminal,
    input: Sender<Vec<u8>>,
    bell: Arc<Bell>,
    exited: Arc<AtomicBool>,
    size: PtySize,
    watcher: Arc<Mutex<Watcher>>,
    /// The process groups that a pause has stopped, in that order.
    paused: Vec<u32>,
}

impl Session {
    /// Starts the user's shell in `cwd`, or in the directory of this process.
    pub(crate) fn start(cwd: Option<&Path>, config: &Config) -> io::Result<Self> {
        Self::start_program(default_shell().as_os_str(), cwd, config)
    }

    fn start_program(program: &OsStr, cwd: Option<&Path>, config: &Config) -> io::Result<Self> {
        let mut command = std::process::Command::new(program);
        if let Some(cwd) = cwd.filter(|dir| dir.is_dir()) {
            command.current_dir(cwd);
        }
        let pty = Pty::spawn(command, FIRST_SIZE)?;
        let (rows, cols) = (FIRST_SIZE.rows.into(), FIRST_SIZE.cols.into());
        let mut terminal = Terminal::new(rows, cols, config.scrollback);
        // Programs may ask for the colours before the window is there.
        terminal.set_palette(config.theme.palette.clone());
        terminal.set_default_cursor_style(config.cursor);
        let terminal = Arc::new(Mutex::new(terminal));
        let watcher = Arc::new(Mutex::new(Watcher::new(pid(pty.shell_pid()))));
        let bell = Arc::new(Bell::default());
        let exited = Arc::new(AtomicBool::new(false));
        let (input, queue) = mpsc::channel();

        let writer = pty.try_clone_io()?;
        thread::Builder::new()
            .name("pty-write".into())
            .spawn(move || write_loop(writer, &queue))?;
        let reader = Reader {
            file: pty.try_clone_io()?,
            terminal: Arc::clone(&terminal),
            replies: input.clone(),
            bell: Arc::clone(&bell),
        };
        let ended = Arc::clone(&exited);
        thread::Builder::new().name("pty-read".into()).spawn(move || {
            let bell = Arc::clone(&reader.bell);
            reader.run();
            ended.store(true, Ordering::Release);
            bell.ring();
        })?;
        Ok(Self {
            pty,
            terminal,
            input,
            bell,
            exited,
            size: FIRST_SIZE,
            watcher,
            paused: Vec::new(),
        })
    }

    /// Calls `wake` from another thread whenever there is something new. The
    /// window then has to call [`Self::answer`].
    pub(crate) fn set_waker(&self, wake: impl Fn() + Send + 'static) {
        *lock(&self.bell.waker) = Some(Box::new(wake));
        // Output from before now has rung a bell that nobody heard.
        self.bell.ringing.store(false, Ordering::Release);
        self.bell.ring();
    }

    /// Takes the events that happened since the last call.
    pub(crate) fn answer(&self) -> Vec<Event> {
        // Reset first: a change after this line has to ring again.
        self.bell.ringing.store(false, Ordering::Release);
        self.terminal().take_events()
    }

    /// Whether the shell and everything it started have ended.
    pub(crate) fn has_exited(&self) -> bool {
        self.exited.load(Ordering::Acquire)
    }

    /// Applies changed settings.
    pub(crate) fn configure(&self, config: &Config) {
        let mut terminal = self.terminal();
        terminal.set_palette(config.theme.palette.clone());
        terminal.set_default_cursor_style(config.cursor);
        terminal.set_scrollback(config.scrollback);
    }

    /// Writes the fetch above the prompt, once it is ready. The shell does not
    /// wait for it.
    pub(crate) fn show_fetch(&self, config: Arc<Config>) {
        let (terminal, bell) = (Arc::clone(&self.terminal), Arc::clone(&self.bell));
        // Not on the worker: a slow function of the user would hold up the
        // meters of all tabs.
        thread::spawn(move || {
            let fetch = Fetch::gather(&config);
            let mut terminal = lock(&terminal);
            let rows = fetch.rows(terminal.cols());
            if terminal.insert_above_prompt(rows) {
                drop(terminal);
                bell.ring();
            }
        });
    }

    // --- Processes ------------------------------------------------------------

    /// Measures the processes in the background and hands the result to
    /// `done`, on another thread.
    pub(crate) fn measure(&self, done: impl FnOnce(Snapshot) + Send + 'static) {
        let foreground = self.pty.foreground_pgid().map(pid);
        let watcher = Arc::clone(&self.watcher);
        worker::run(move || done(lock(&watcher).measure(foreground)));
    }

    /// What closing this session would interrupt, if it is on the list.
    pub(crate) fn risk(&self, guard: &[String]) -> Option<String> {
        risk(pid(self.pty.shell_pid()), guard)
    }

    pub(crate) fn is_paused(&self) -> bool {
        !self.paused.is_empty()
    }

    /// Freezes the program in the foreground.
    pub(crate) fn pause(&mut self) -> io::Result<()> {
        let Some(foreground) = self.pty.foreground_pgid() else { return Ok(()) };
        for group in stop_order(pid(self.pty.shell_pid()), pid(foreground)) {
            let group = group.unsigned_abs();
            if let Err(error) = signal_group(group, Signal::STOP) {
                // Programs of root refuse. Then nothing should stay stopped.
                self.resume();
                return Err(error);
            }
            self.paused.push(group);
        }
        Ok(())
    }

    /// Lets everything continue that [`Self::pause`] has stopped.
    pub(crate) fn resume(&mut self) {
        // Backwards: see `stop_order`.
        while let Some(group) = self.paused.pop() {
            // Fails if the program was killed in the meantime.
            let _ = signal_group(group, Signal::CONT);
        }
    }

    // --- Terminal -------------------------------------------------------------

    /// The terminal, locked. Keep it only briefly, because output waits.
    pub(crate) fn terminal(&self) -> MutexGuard<'_, Terminal> {
        lock(&self.terminal)
    }

    pub(crate) fn shared_terminal(&self) -> SharedTerminal {
        Arc::clone(&self.terminal)
    }

    /// Sends bytes to the shell.
    pub(crate) fn write(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            // Fails only after the shell has ended, when nobody would read it.
            let _ = self.input.send(bytes);
        }
    }

    /// Changes the size of the terminal and tells the program in it.
    pub(crate) fn resize(&mut self, rows: usize, cols: usize, cell_size: (u32, u32)) {
        let limit = |n: usize| u16::try_from(n).unwrap_or(u16::MAX).max(1);
        let cell = (limit(cell_size.0 as usize), limit(cell_size.1 as usize));
        let size = PtySize {
            rows: limit(rows),
            cols: limit(cols),
            width_px: limit(cols).saturating_mul(cell.0),
            height_px: limit(rows).saturating_mul(cell.1),
        };
        if size == self.size {
            return;
        }
        self.size = size;
        self.terminal().resize(size.rows.into(), size.cols.into(), cell);
        // The PTY only refuses this once the shell has gone.
        let _ = self.pty.resize(size);
    }
}

struct Reader {
    file: File,
    terminal: SharedTerminal,
    replies: Sender<Vec<u8>>,
    bell: Arc<Bell>,
}

impl Reader {
    fn run(mut self) {
        let mut buffer = vec![0; READ_BUFFER];
        // An error is the normal end: the kernel reports EIO when the last
        // program on the PTY has gone.
        while let Ok(count @ 1..) = self.file.read(&mut buffer) {
            let (replies, mid_frame) = {
                let mut terminal = lock(&self.terminal);
                terminal.feed(&buffer[..count]);
                (terminal.take_replies(), terminal.is_synchronizing())
            };
            if !replies.is_empty() {
                let _ = self.replies.send(replies);
            }
            self.bell.ring();
            if mid_frame {
                self.wait_for_frame();
            }
        }
    }

    /// If the rest of the frame does not come, shows what there is.
    fn wait_for_frame(&self) {
        let mut fds = [PollFd::new(&self.file, PollFlags::IN)];
        if matches!(poll(&mut fds, Some(&SYNC_WAIT)), Ok(0)) {
            self.bell.ring();
        }
    }
}

fn write_loop(mut pty: File, queue: &Receiver<Vec<u8>>) {
    // Ends when the session is dropped or the shell is gone.
    while let Ok(bytes) = queue.recv() {
        if pty.write_all(&bytes).is_err() {
            return;
        }
    }
}

/// The kernel's process IDs are signed, but always positive.
fn pid(id: u32) -> i32 {
    id.cast_signed()
}

/// Locks a mutex. If another thread panicked while holding it, the terminal
/// may show something odd, but closing the window would be worse.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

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

    /// A plain shell, because the user's own one may do anything at its start.
    fn start(cwd: Option<&Path>) -> Session {
        Session::start_program("/bin/sh".as_ref(), cwd, &Config::default()).expect("shell starts")
    }

    fn screen(session: &Session) -> String {
        let terminal = session.terminal();
        let mut text = String::new();
        for row in 0..terminal.rows() {
            terminal.grid().row(row).cells.iter().for_each(|cell| cell.push_text(&mut text));
        }
        text
    }

    #[test]
    fn a_shell_runs_answers_queries_and_exits() {
        let mut session = start(Some(Path::new("/")));
        let (sender, woken) = mpsc::channel();
        session.set_waker(move || {
            let _ = sender.send(());
        });
        session.resize(30, 100, (10, 20));
        // The parentheses keep the typed command itself from matching.
        session.write(b"echo $((40+2))-$(stty size | tr ' ' x)\n".to_vec());
        assert!(wait_for(|| screen(&session).contains("42-30x100")), "{}", screen(&session));
        assert!(woken.try_recv().is_ok());
        session.write(b"exit\n".to_vec());
        assert!(wait_for(|| session.has_exited()));
    }

    #[test]
    fn a_paused_program_stands_still_and_the_shell_does_not_notice() {
        let mut session = start(None);
        session.resize(40, 200, (10, 20));
        let shell = session.pty.foreground_pgid();
        session.write(
            b"i=0; while [ $i -lt 9999 ]; do i=$((i+1)); echo n=$i; sleep 0.01; done\n".to_vec(),
        );
        assert!(wait_for(|| screen(&session).contains("n=20")), "{}", screen(&session));

        session.pause().expect("our own processes");
        assert!(session.is_paused());
        thread::sleep(Duration::from_millis(100));
        let before = screen(&session);
        thread::sleep(Duration::from_millis(200));
        assert_eq!(screen(&session), before);

        session.resume();
        assert!(wait_for(|| screen(&session) != before));
        assert!(!screen(&session).contains("uspended") && !screen(&session).contains("topped"));
        assert!(shell.is_some());
    }

    #[test]
    fn the_fetch_appears_above_the_prompt() {
        let session = start(None);
        session.show_fetch(Arc::new(Config::default()));
        assert!(wait_for(|| screen(&session).contains("Kernel")), "{}", screen(&session));
    }
}

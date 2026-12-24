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

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use extilon_core::terminal::{Event, Terminal};
use extilon_pty::{Pty, PtySize, default_shell};
use extilon_render::SharedTerminal;
use rustix::event::{PollFd, PollFlags, Timespec, poll};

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
}

impl Session {
    /// Starts the user's shell in `cwd`, keeping `scrollback` rows of history.
    pub(crate) fn start(cwd: Option<&Path>, scrollback: usize) -> io::Result<Self> {
        let pty = Pty::spawn(default_shell().as_os_str(), cwd, FIRST_SIZE)?;
        let (rows, cols) = (FIRST_SIZE.rows.into(), FIRST_SIZE.cols.into());
        let terminal = Arc::new(Mutex::new(Terminal::new(rows, cols, scrollback)));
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
        Ok(Self { pty, terminal, input, bell, exited, size: FIRST_SIZE })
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

    pub(crate) fn pty(&self) -> &Pty {
        &self.pty
    }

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
        let mut session = Session::start(Some(Path::new("/")), 100).expect("shell starts");
        let (sender, woken) = mpsc::channel();
        session.set_waker(move || {
            let _ = sender.send(());
        });
        session.resize(30, 100, (10, 20));
        // The parentheses keep the typed command itself from matching.
        session.write(b"echo $((40+2))-$(stty size | tr ' ' x)\n".to_vec());
        assert!(wait_for(|| screen(&session).contains("42-30x100")), "{}", screen(&session));
        assert!(woken.try_recv().is_ok());
        session.write(b"\x03exit\n".to_vec());
        assert!(wait_for(|| session.has_exited()));
    }
}

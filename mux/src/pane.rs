// SPDX-License-Identifier: GPL-3.0-or-later
//! One shell with its terminal.

use std::collections::BTreeMap;
use std::io;
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::process::{Child, Command};
use std::sync::{Arc, Mutex};

use extilon_core::terminal::{Event, Patch, Terminal};
use extilon_procwatch::{Watcher, risk, stop_order};
use extilon_proto::{Adopted, NextShell, PaneId, PaneSize, Settings, Start};
use extilon_pty::{Pty, PtySize, default_shell, signal_group};
use rustix::io::Errno;
use rustix::process::Signal;

use crate::client::{ClientId, flush};

/// Size of the very first pane, until its window knows better.
pub(crate) const FIRST_SIZE: PaneSize = PaneSize { rows: 24, cols: 80, cell: (0, 0) };

/// Where and with what environment the shell of a pane runs.
#[derive(Debug, Clone)]
struct Home {
    env: Vec<(String, String)>,
    cwd: Option<PathBuf>,
}

pub(crate) struct Pane {
    pty: Pty,
    terminal: Terminal,
    size: PaneSize,
    /// The size it has in each window that shows it.
    wanted: BTreeMap<ClientId, PaneSize>,
    /// Input that the program did not read yet.
    unsent: Vec<u8>,
    watcher: Arc<Mutex<Watcher>>,
    /// The process groups that a pause has stopped, in that order.
    paused: Vec<u32>,
    /// Where to start a shell when the command of this pane ends. `None` if it
    /// is a shell already.
    next: Option<Home>,
}

impl Pane {
    /// Starts a shell, or a command with a shell to follow.
    pub(crate) fn start(
        start: &Start,
        inherited_cwd: Option<PathBuf>,
        env: &[(String, String)],
        settings: &Settings,
        size: PaneSize,
    ) -> io::Result<Self> {
        let cwd = start.cwd.as_ref().map(PathBuf::from).or(inherited_cwd);
        let home = Home { env: env.to_vec(), cwd: cwd.filter(|dir| dir.is_dir()) };
        let pty = home.spawn(start.command.as_deref(), size)?;
        let mut terminal = Terminal::new(size.rows.into(), size.cols.into(), settings.scrollback);
        // Programs may ask for the colours before any window has seen them.
        terminal.set_palette((*settings.palette).clone());
        terminal.set_default_cursor_style(settings.cursor);
        Ok(Self {
            watcher: watcher(&pty),
            pty,
            terminal,
            size,
            wanted: BTreeMap::new(),
            unsent: Vec::new(),
            paused: Vec::new(),
            next: start.command.is_some().then_some(home),
        })
    }

    /// Takes over a pane from another process, with the master end of its PTY.
    pub(crate) fn adopt(pane: Adopted, master: OwnedFd, settings: &Settings) -> io::Result<Self> {
        let mut terminal: Terminal =
            postcard::from_bytes(&pane.terminal).map_err(io::Error::other)?;
        terminal.set_default_cursor_style(settings.cursor);
        terminal.set_scrollback(settings.scrollback);
        rustix::io::ioctl_fionbio(&master, true)?;
        let pty = Pty::adopt(master, pane.shell_pid);
        let next = pane.next.map(|next| Home { env: next.env, cwd: next.cwd.map(PathBuf::from) });
        Ok(Self {
            watcher: watcher(&pty),
            pty,
            terminal,
            size: pane.size,
            wanted: BTreeMap::new(),
            unsent: pane.unsent,
            paused: pane.paused,
            next,
        })
    }

    /// Lets go of the pane, so that another process can [`Self::adopt`] it.
    /// Gives the handle to reap its shell if this process started it.
    pub(crate) fn release(self, id: PaneId) -> (Adopted, OwnedFd, Option<Child>) {
        let shell_pid = self.pty.shell_pid();
        let (master, child) = self.pty.release();
        let next = self.next.map(|home| NextShell {
            env: home.env,
            cwd: home.cwd.and_then(|cwd| cwd.into_os_string().into_string().ok()),
        });
        let pane = Adopted {
            id,
            // Only types without a known length can fail, and there are none.
            terminal: postcard::to_stdvec(&self.terminal).unwrap_or_default(),
            shell_pid,
            size: self.size,
            unsent: self.unsent,
            paused: self.paused,
            next,
        };
        (pane, master, child)
    }

    /// Applies changed settings.
    pub(crate) fn configure(&mut self, settings: &Settings) {
        self.terminal.set_palette((*settings.palette).clone());
        self.terminal.set_default_cursor_style(settings.cursor);
        self.terminal.set_scrollback(settings.scrollback);
    }

    pub(crate) fn terminal(&self) -> &Terminal {
        &self.terminal
    }

    pub(crate) fn pty(&self) -> &Pty {
        &self.pty
    }

    // --- Input and output -----------------------------------------------------

    /// Reads what the program has printed. Returns false when the program and
    /// everything it started have ended.
    pub(crate) fn read(&mut self, buffer: &mut [u8]) -> bool {
        // The kernel hands out at most 4 KiB at a time, so this collects them.
        let mut count = 0;
        let open = loop {
            match rustix::io::read(self.pty.master(), &mut buffer[count..]) {
                Ok(0) => break count == buffer.len(),
                Ok(more) => count += more,
                Err(Errno::AGAIN) => break true,
                Err(Errno::INTR) => {}
                // EIO is the normal end: nobody is left on the other side.
                Err(_) => break false,
            }
        };
        self.terminal.feed(&buffer[..count]);
        let replies = self.terminal.take_replies();
        self.write(&replies);
        open || self.start_next()
    }

    /// After the command of a layout, starts a shell in the same place. The
    /// text of the command stays above its prompt.
    ///
    /// Asking a shell to do this, as in `sh -c "command; exec sh"`, does not
    /// work: Ctrl+C can end that shell together with the command.
    fn start_next(&mut self) -> bool {
        let Some(home) = self.next.take() else { return false };
        let Ok(pty) = home.spawn(None, self.size) else { return false };
        self.watcher = watcher(&pty);
        self.pty = pty;
        self.unsent.clear();
        self.paused.clear();
        // The command may have left the terminal in any state. The first two
        // end its screen and settings, and the last starts a new line.
        self.terminal.feed(b"\x1b[?1049l\x1b[!p\x1b[?1000l\x1b[0m\r\n");
        true
    }

    pub(crate) fn take_events(&mut self) -> Vec<Event> {
        self.terminal.take_events()
    }

    /// Sends bytes to the program.
    pub(crate) fn write(&mut self, bytes: &[u8]) {
        self.unsent.extend_from_slice(bytes);
        self.flush();
    }

    pub(crate) fn has_unsent(&self) -> bool {
        !self.unsent.is_empty()
    }

    /// Continues to send. A program that does not read its input keeps it here.
    pub(crate) fn flush(&mut self) {
        let write = |bytes: &[u8]| Ok(rustix::io::write(self.pty.master(), bytes)?);
        if flush(&mut self.unsent, write).is_err() {
            // The program has ended, which `read` notices as well.
            self.unsent.clear();
        }
    }

    /// Writes finished rows above the prompt.
    pub(crate) fn insert(&mut self, rows: Vec<Patch>) {
        self.terminal.insert_above_prompt(rows.into_iter().map(Patch::into_row).collect());
    }

    // --- Size -----------------------------------------------------------------

    pub(crate) fn size(&self) -> PaneSize {
        self.size
    }

    /// Notes how large the pane is in a window.
    pub(crate) fn set_size(&mut self, client: ClientId, size: PaneSize) {
        self.wanted.insert(client, size);
        self.fit();
    }

    /// Forgets the size in a window that does not show the pane any more.
    pub(crate) fn forget(&mut self, client: ClientId) {
        self.wanted.remove(&client);
        self.fit();
    }

    /// Takes the smallest size, so that every window can show everything. This
    /// is what tmux does as well. Without a window, the last size stays.
    fn fit(&mut self) {
        let Some(size) = self.wanted.values().copied().reduce(|a, b| PaneSize {
            rows: a.rows.min(b.rows),
            cols: a.cols.min(b.cols),
            ..a
        }) else {
            return;
        };
        let size = PaneSize { rows: size.rows.max(1), cols: size.cols.max(1), ..size };
        if size != self.size {
            self.size = size;
            self.terminal.resize(size.rows.into(), size.cols.into(), size.cell);
            // The PTY only refuses this once the program has gone.
            let _ = self.pty.resize(pty_size(size));
        }
    }

    // --- Processes ------------------------------------------------------------

    pub(crate) fn watcher(&self) -> Arc<Mutex<Watcher>> {
        Arc::clone(&self.watcher)
    }

    /// The process group in the foreground.
    pub(crate) fn foreground(&self) -> Option<i32> {
        self.pty.foreground_pgid().map(pid)
    }

    /// The working directory of the shell.
    pub(crate) fn cwd(&self) -> Option<PathBuf> {
        std::fs::read_link(format!("/proc/{}/cwd", self.pty.shell_pid())).ok()
    }

    /// What closing this pane would interrupt, if it is on the list.
    pub(crate) fn risk(&self, guard: &[String]) -> Option<String> {
        risk(pid(self.pty.shell_pid()), guard)
    }

    pub(crate) fn is_paused(&self) -> bool {
        !self.paused.is_empty()
    }

    /// Freezes the program in the foreground.
    pub(crate) fn pause(&mut self) -> io::Result<()> {
        // In a script full of short commands, the one in the foreground may
        // have ended before the signal arrives. Then it is the next one's turn.
        for _ in 0..20 {
            match self.try_to_pause() {
                Err(error) if error.raw_os_error() == Some(Errno::SRCH.raw_os_error()) => {}
                result => return result,
            }
        }
        self.try_to_pause()
    }

    fn try_to_pause(&mut self) -> io::Result<()> {
        let Some(foreground) = self.foreground().filter(|_| !self.is_paused()) else {
            return Ok(());
        };
        for group in stop_order(pid(self.pty.shell_pid()), foreground) {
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
}

impl Home {
    fn spawn(&self, command: Option<&str>, size: PaneSize) -> io::Result<Pty> {
        // The window's environment decides, because the daemon may have been
        // started long ago, in another login.
        let shell = self.env.iter().find(|(name, value)| name == "SHELL" && !value.is_empty());
        let shell = shell.map_or_else(default_shell, |(_, shell)| shell.into());
        let mut program = Command::new(shell);
        program.env_clear().envs(self.env.iter().map(|(name, value)| (name, value)));
        if let Some(command) = command {
            // Interactive, so that aliases and the PATH of .zshrc work. Without
            // the second line, shells replace themselves with the program, and
            // it would no longer count as one that runs in a shell.
            program.args(["-i", "-c", &format!("{command}\n:")]);
        }
        if let Some(cwd) = &self.cwd {
            program.current_dir(cwd);
        }
        let pty = Pty::spawn(program, pty_size(size))?;
        rustix::io::ioctl_fionbio(pty.master(), true)?;
        Ok(pty)
    }
}

fn watcher(pty: &Pty) -> Arc<Mutex<Watcher>> {
    Arc::new(Mutex::new(Watcher::new(pid(pty.shell_pid()))))
}

fn pty_size(size: PaneSize) -> PtySize {
    PtySize {
        rows: size.rows,
        cols: size.cols,
        width_px: size.cols.saturating_mul(size.cell.0),
        height_px: size.rows.saturating_mul(size.cell.1),
    }
}

/// The kernel's process IDs are signed, but always positive.
fn pid(id: u32) -> i32 {
    id.cast_signed()
}

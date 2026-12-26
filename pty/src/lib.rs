// SPDX-License-Identifier: GPL-3.0-or-later
//! Spawns the shell on a pseudo-terminal and moves bytes in both directions.
//!
//! A pseudo-terminal (PTY) is a pair of connected file descriptors. The shell
//! gets the *slave* end and believes it is a real terminal. We keep the
//! *master* end: what we write there is the shell's keyboard input, and what
//! we read there is its output.

use std::fs::File;
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use rustix::fs::{Mode, OFlags};
use rustix::process::{Pid, Signal};
use rustix::pty::OpenptFlags;
use rustix::termios::Winsize;

/// The size of the terminal, in cells and in pixels.
///
/// Programs that draw images ask for the pixel size; everything else only
/// looks at rows and columns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PtySize {
    /// Number of rows.
    pub rows: u16,
    /// Number of columns.
    pub cols: u16,
    /// Width of the whole grid in pixels.
    pub width_px: u16,
    /// Height of the whole grid in pixels.
    pub height_px: u16,
}

impl From<PtySize> for Winsize {
    fn from(size: PtySize) -> Self {
        Winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.width_px,
            ws_ypixel: size.height_px,
        }
    }
}

/// A shell running on its own pseudo-terminal.
///
/// Dropping it hangs up the shell, the way closing a terminal window does.
#[derive(Debug)]
pub struct Pty {
    master: OwnedFd,
    shell_pid: u32,
    /// `None` if another process started the shell and handed it over, or
    /// while dropping, when a clean-up thread takes it over.
    child: Option<Child>,
}

impl Pty {
    /// Runs `command`, usually a shell, on a new pseudo-terminal of the given
    /// size.
    ///
    /// # Errors
    ///
    /// Fails if the kernel has no PTY left or if the shell cannot be started.
    pub fn spawn(mut command: Command, size: PtySize) -> io::Result<Self> {
        // CLOEXEC keeps this fd out of every program that any tab starts.
        let master =
            rustix::pty::openpt(OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC)?;
        rustix::pty::grantpt(&master)?;
        rustix::pty::unlockpt(&master)?;
        rustix::termios::tcsetwinsize(&master, size.into())?;

        let slave_path = rustix::pty::ptsname(&master, Vec::new())?;
        let slave = rustix::fs::open(
            slave_path.as_c_str(),
            OFlags::RDWR | OFlags::NOCTTY | OFlags::CLOEXEC,
            Mode::empty(),
        )?;

        command
            .stdin(Stdio::from(slave.try_clone()?))
            .stdout(Stdio::from(slave.try_clone()?))
            .stderr(Stdio::from(slave))
            // xterm-256color is the one terminfo entry that exists on every
            // machine you may ssh to, and Extilon implements what it promises.
            .env("TERM", "xterm-256color")
            .env("COLORTERM", "truecolor")
            .env("TERM_PROGRAM", "extilon")
            .env("TERM_PROGRAM_VERSION", env!("CARGO_PKG_VERSION"))
            // These describe the terminal Extilon was started from, not us.
            .env_remove("COLUMNS")
            .env_remove("LINES");
        // SAFETY: the closure runs in the child between fork and exec, where
        // only async-signal-safe calls are allowed. It makes plain system calls
        // and does not allocate.
        unsafe { command.pre_exec(become_session_leader) };

        let child = command.spawn()?;
        Ok(Self { master, shell_pid: child.id(), child: Some(child) })
    }

    /// Takes over a shell that another process has started, from the master
    /// end of its PTY. That process stays its parent and reaps it.
    pub fn adopt(master: OwnedFd, shell_pid: u32) -> Self {
        Self { master, shell_pid, child: None }
    }

    /// Lets go of the shell without hanging it up, so that another process can
    /// [`adopt`](Self::adopt) it. Gives the master end and, if this process
    /// started the shell, the handle that has to reap it.
    pub fn release(self) -> (OwnedFd, Option<Child>) {
        let mut this = std::mem::ManuallyDrop::new(self);
        let child = this.child.take();
        // SAFETY: `this` is never used or dropped again, so the fd is moved
        // out exactly once.
        let master = unsafe { std::ptr::read(&raw const this.master) };
        (master, child)
    }

    /// Process ID of the shell.
    pub fn shell_pid(&self) -> u32 {
        self.shell_pid
    }

    /// The master end, for system calls such as `tcgetpgrp`.
    pub fn master(&self) -> BorrowedFd<'_> {
        self.master.as_fd()
    }

    /// A second handle to the master end, to read or write from another thread.
    ///
    /// Reading fails with `EIO` once the shell and all its children are gone.
    ///
    /// # Errors
    ///
    /// Fails if the process has run out of file descriptors.
    pub fn try_clone_io(&self) -> io::Result<File> {
        Ok(File::from(self.master.try_clone()?))
    }

    /// Tells the kernel the new size, which sends SIGWINCH to the program.
    ///
    /// # Errors
    ///
    /// Fails if the kernel rejects the request.
    pub fn resize(&self, size: PtySize) -> io::Result<()> {
        Ok(rustix::termios::tcsetwinsize(&self.master, size.into())?)
    }

    /// A stopped process only acts on SIGHUP after SIGCONT, so a paused tab
    /// needs both. Failures mean the process is already gone.
    fn hang_up(&self) {
        for pgid in [Some(self.shell_pid), self.foreground_pgid()].into_iter().flatten() {
            let _ = signal_group(pgid, Signal::HUP);
            let _ = signal_group(pgid, Signal::CONT);
        }
    }

    /// Process group that currently owns the terminal, if there is one.
    pub fn foreground_pgid(&self) -> Option<u32> {
        let pgid = rustix::termios::tcgetpgrp(&self.master).ok()?;
        u32::try_from(pgid.as_raw_nonzero().get()).ok()
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        let Some(mut child) = self.child.take() else {
            // An adopted shell is not ours to reap. Its ID may already belong
            // to somebody else, unless it still leads the session of the PTY.
            let sid = rustix::termios::tcgetsid(&self.master).ok();
            if sid.is_some_and(|sid| sid.as_raw_nonzero().get().cast_unsigned() == self.shell_pid) {
                self.hang_up();
            }
            return;
        };
        if let Ok(Some(_)) = child.try_wait() {
            return;
        }
        self.hang_up();
        // Reap the shell off-thread, because it may take a moment to save its
        // history. SIGKILL is the last resort for one that ignores the hangup.
        std::thread::spawn(move || {
            for _ in 0..50 {
                if !matches!(child.try_wait(), Ok(None)) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
        });
    }
}

/// Makes the calling process the leader of a new session whose controlling
/// terminal is its stdin. Job control (Ctrl+C, Ctrl+Z) depends on this.
fn become_session_leader() -> io::Result<()> {
    // Ignored signals stay ignored in every program started from here. Scripts
    // start background jobs with SIGINT ignored, so without this, Ctrl+C would
    // do nothing in a terminal that was started by `extilon &` in a script.
    for signal in 1..32 {
        // SAFETY: SIG_DFL runs no code of ours. The kernel refuses the signals
        // that cannot be changed, which is fine.
        unsafe { libc::signal(signal, libc::SIG_DFL) };
    }
    rustix::process::setsid()?;
    rustix::process::ioctl_tiocsctty(rustix::stdio::stdin())?;
    Ok(())
}

/// Sends a signal to every process in a group.
///
/// # Errors
///
/// Fails if the group no longer exists or belongs to another user.
pub fn signal_group(pgid: u32, signal: Signal) -> io::Result<()> {
    let pid = i32::try_from(pgid).ok().and_then(Pid::from_raw);
    // Group 1 is refused as well: `kill(-1)` would signal every process we own.
    let pid = pid.filter(|p| !p.is_init()).ok_or(io::ErrorKind::InvalidInput)?;
    Ok(rustix::process::kill_process_group(pid, signal)?)
}

/// The user's shell: `$SHELL`, or `/bin/sh` when it is unset.
pub fn default_shell() -> PathBuf {
    std::env::var_os("SHELL")
        .filter(|shell| !shell.is_empty())
        .map_or_else(|| PathBuf::from("/bin/sh"), PathBuf::from)
}

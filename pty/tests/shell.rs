// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs real shells on real pseudo-terminals.

use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use extilon_pty::{Pty, PtySize, signal_group};

const SIZE: PtySize = PtySize { rows: 24, cols: 80, width_px: 800, height_px: 480 };

fn spawn() -> Pty {
    let mut shell = Command::new("/bin/sh");
    shell.current_dir("/");
    Pty::spawn(shell, SIZE).expect("sh starts")
}

/// Types `script` and returns everything printed until the shell exits.
fn run(pty: &Pty, script: &str) -> String {
    let mut io = pty.try_clone_io().expect("fd");
    io.write_all(script.as_bytes()).expect("write");
    let mut out = Vec::new();
    let mut buf = [0; 4096];
    // The read fails with EIO when the last process on the PTY is gone.
    while let Ok(n @ 1..) = io.read(&mut buf) {
        out.extend_from_slice(&buf[..n]);
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn wait_until(mut ready: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if ready() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

#[test]
fn shell_sees_a_terminal_with_our_size_directory_and_environment() {
    let pty = spawn();
    let out = run(&pty, "stty size; pwd; tty; echo $TERM $COLORTERM; exit\n");
    assert!(out.contains("24 80"), "{out}");
    assert!(out.contains("\r\n/\r\n"), "{out}");
    assert!(out.contains("/dev/pts/"), "{out}");
    assert!(out.contains("xterm-256color truecolor"), "{out}");
}

#[test]
fn resize_reaches_the_shell() {
    let pty = spawn();
    pty.resize(PtySize { rows: 50, cols: 132, ..SIZE }).expect("resize");
    assert!(run(&pty, "stty size; exit\n").contains("50 132"));
}

#[test]
fn foreground_group_follows_the_running_command() {
    let pty = spawn();
    let mut io = pty.try_clone_io().expect("fd");
    assert!(wait_until(|| pty.foreground_pgid() == Some(pty.shell_pid())));
    io.write_all(b"set -m; sleep 30\n").expect("write");
    assert!(wait_until(|| pty.foreground_pgid().is_some_and(|p| p != pty.shell_pid())));
}

#[test]
fn dropping_the_pty_ends_the_shell_even_when_it_is_stopped() {
    let pty = spawn();
    let pid = pty.shell_pid();
    signal_group(pid, rustix::process::Signal::STOP).expect("stop");
    drop(pty);
    assert!(wait_until(|| !Path::new(&format!("/proc/{pid}")).exists()));
}

#[test]
fn signalling_group_zero_or_one_is_refused() {
    use rustix::process::Signal;
    assert!(signal_group(0, Signal::CONT).is_err());
    assert!(signal_group(1, Signal::CONT).is_err());
}

#[test]
fn a_missing_shell_is_an_error() {
    assert!(Pty::spawn(Command::new("/no/such/shell"), SIZE).is_err());
}

#[test]
fn ctrl_c_works_even_if_the_terminal_itself_ignores_it() {
    // SAFETY: SIG_IGN runs no code. Other tests do not depend on SIGINT.
    unsafe { libc::signal(libc::SIGINT, libc::SIG_IGN) };
    let pty = Pty::spawn(Command::new("/bin/cat"), SIZE).expect("cat starts");
    let mut io = pty.try_clone_io().expect("fd");
    io.write_all(b"\x03").expect("write");
    // Only ends if the signal reaches it.
    let mut out = Vec::new();
    let _ = io.read_to_end(&mut out);
    assert_eq!(out, b"^C");
}

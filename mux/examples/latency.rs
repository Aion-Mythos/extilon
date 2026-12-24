// SPDX-License-Identifier: GPL-3.0-or-later
//! Measures what the daemon costs: how much later a typed character arrives in
//! the window's copy of the terminal, and how much memory the daemon needs.
//!
//! Run it with the finished daemon, because the debug build is far slower:
//!
//! ```text
//! cargo build --release && cargo run --release -p extilon-mux --example latency
//! ```
//!
//! Both ways end where drawing starts, which is the same with and without the
//! daemon. The echo comes from the kernel, so no shell adds to the time.

use std::error::Error;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};
use std::{env, fs, thread};

use extilon_core::terminal::{CursorStyle, Terminal};
use extilon_layout::Layout;
use extilon_proto::{
    ConnectError, Connection, Named, PaneId, PaneSize, Settings, Start, ToDaemon, ToWindow,
};
use extilon_pty::{Pty, PtySize};

const KEYS: usize = 1000;
/// Between two keys. Much faster than anyone types, but slow enough for the
/// processor to go to sleep in between, as it does in real use.
const PAUSE: Duration = Duration::from_millis(10);
const ROWS: u16 = 50;
const COLS: u16 = 200;

fn main() -> Result<(), Box<dyn Error>> {
    let daemon = Daemon::start()?;
    let mut window = Window::open(&daemon.socket, "1", Some("stty -icanon; exec cat > /dev/null"))?;
    thread::sleep(Duration::from_millis(300));
    let through_daemon = measure(|key| window.type_key(key))?;
    let direct = direct()?;
    print("without daemon", &direct);
    print("with daemon", &through_daemon);
    let added = |share| at(&through_daemon, share) - at(&direct, share);
    println!("added           median {:.3} ms, 99% {:.3} ms", added(0.5), added(0.99));

    let _second = Window::open(&daemon.socket, "2", None)?;
    let _third = Window::open(&daemon.socket, "3", None)?;
    thread::sleep(Duration::from_secs(1));
    println!("memory          {} with three sessions", daemon.memory()?);
    for name in ["4", "5", "6"] {
        Window::open(&daemon.socket, name, Some("seq -f '%0100g' 20000"))?.read_until("20000")?;
    }
    println!("memory          {} with three more, 10000 rows of history each", daemon.memory()?);
    Ok(())
}

/// Times one key after the other, in milliseconds, sorted.
fn measure(
    mut type_key: impl FnMut(u8) -> Result<(), Box<dyn Error>>,
) -> Result<Vec<f64>, Box<dyn Error>> {
    let mut times = Vec::new();
    for key in (b'a'..=b'z').cycle().take(KEYS) {
        thread::sleep(PAUSE);
        let start = Instant::now();
        type_key(key)?;
        times.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(f64::total_cmp);
    Ok(times)
}

/// The same without a daemon: a program on a PTY, read by its own window.
fn direct() -> Result<Vec<f64>, Box<dyn Error>> {
    let mut command = Command::new("/bin/sh");
    command.args(["-c", "stty -icanon; exec cat > /dev/null"]);
    let size = PtySize { rows: ROWS, cols: COLS, width_px: 0, height_px: 0 };
    let pty = Pty::spawn(command, size)?;
    let mut io = pty.try_clone_io()?;
    let mut terminal = Terminal::new(ROWS.into(), COLS.into(), 10_000);
    thread::sleep(Duration::from_millis(300));
    measure(|key| {
        io.write_all(&[key])?;
        let mut bytes = [0; 4096];
        while last_character(&terminal) != Some(key.into()) {
            let count = io.read(&mut bytes)?;
            terminal.feed(&bytes[..count]);
        }
        Ok(())
    })
}

fn at(times: &[f64], share: f64) -> f64 {
    times[(times.len() as f64 * share) as usize]
}

fn print(what: &str, times: &[f64]) {
    let (median, high, max) = (at(times, 0.5), at(times, 0.99), times[times.len() - 1]);
    println!("{what:15} median {median:.3} ms, 99% {high:.3} ms, slowest {max:.3} ms");
}

/// The character that was typed last.
fn last_character(terminal: &Terminal) -> Option<char> {
    let cursor = terminal.cursor();
    let cells = &terminal.grid().row(cursor.row).cells;
    // In the last column, the cursor stays on the character.
    if cursor.col + 1 == cells.len() && cells[cursor.col].ch != ' ' {
        return Some(cells[cursor.col].ch);
    }
    Some(cells[cursor.col.checked_sub(1)?].ch)
}

/// The real program, with a directory of its own for the socket.
struct Daemon {
    process: Child,
    dir: PathBuf,
    socket: PathBuf,
}

impl Daemon {
    fn start() -> Result<Self, Box<dyn Error>> {
        let dir = env::temp_dir().join(format!("extilon-latency-{}", std::process::id()));
        fs::create_dir(&dir)?;
        // This program is in target/release/examples.
        let program = env::current_exe()?.with_file_name("../extilon-mux");
        let process = Command::new(program).env("XDG_RUNTIME_DIR", &dir).spawn()?;
        Ok(Self { process, socket: dir.join("extilon/mux.sock"), dir })
    }

    /// Its share of the memory, as the kernel counts it.
    fn memory(&self) -> Result<String, Box<dyn Error>> {
        let text = fs::read_to_string(format!("/proc/{}/smaps_rollup", self.process.id()))?;
        let line = |name| text.lines().find_map(|line| line.strip_prefix(name)).unwrap_or("?");
        let megabytes = |name| {
            let kilobytes: Option<f64> =
                line(name).split_whitespace().next().and_then(|text| text.parse().ok());
            kilobytes.unwrap_or(f64::NAN) / 1024.0
        };
        Ok(format!("{:.1} MB (PSS), {:.1} MB (RSS)", megabytes("Pss:"), megabytes("Rss:")))
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        // It hangs up its shells when their terminals go.
        let _ = self.process.kill();
        let _ = self.process.wait();
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// A window without a picture.
struct Window {
    connection: Connection,
    terminal: Terminal,
    pane: PaneId,
}

impl Window {
    fn open(socket: &Path, name: &str, command: Option<&str>) -> Result<Self, Box<dyn Error>> {
        let mut connection = connect(socket)?;
        connection.send(&ToDaemon::Settings(Settings {
            palette: Box::default(),
            cursor: CursorStyle::default(),
            scrollback: 10_000,
            guard: Vec::new(),
        }))?;
        let start = Start { cwd: Some("/".into()), command: command.map(Into::into) };
        connection.send(&ToDaemon::Attach {
            session: Named::Name(name.into()),
            start: Layout::Pane(start),
            env: vec![("SHELL".into(), "/bin/sh".into()), ("PATH".into(), "/usr/bin:/bin".into())],
        })?;
        let pane = loop {
            if let ToWindow::Session(session) = connection.receive()? {
                break session.tabs[0].focus;
            }
        };
        let size = PaneSize { rows: ROWS, cols: COLS, cell: (9, 21) };
        connection.send(&ToDaemon::Resize { pane, size })?;
        Ok(Self { connection, terminal: Terminal::new(1, 1, 0), pane })
    }

    fn receive(&mut self) -> Result<(), Box<dyn Error>> {
        if let ToWindow::Update { update, .. } = self.connection.receive()? {
            self.terminal.apply(update);
        }
        Ok(())
    }

    fn type_key(&mut self, key: u8) -> Result<(), Box<dyn Error>> {
        self.connection.send(&ToDaemon::Input { pane: self.pane, bytes: vec![key] })?;
        while last_character(&self.terminal) != Some(key.into()) {
            self.receive()?;
        }
        Ok(())
    }

    /// Reads until a row starts with zeros and ends with `text`.
    fn read_until(mut self, text: &str) -> Result<(), Box<dyn Error>> {
        loop {
            self.receive()?;
            let grid = self.terminal.grid();
            let found = (0..grid.rows()).any(|row| {
                let row: String = grid.row(row).cells.iter().map(|cell| cell.ch).collect();
                row.trim_end().strip_suffix(text).is_some_and(|rest| rest.starts_with("00"))
            });
            if found {
                return Ok(());
            }
        }
    }
}

fn connect(socket: &Path) -> Result<Connection, ConnectError> {
    let start = Instant::now();
    loop {
        match Connection::open(socket) {
            Err(ConnectError::NotRunning) if start.elapsed() < Duration::from_secs(5) => {
                thread::sleep(Duration::from_millis(1));
            }
            result => return result,
        }
    }
}

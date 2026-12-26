// SPDX-License-Identifier: GPL-3.0-or-later
//! Finding the daemon, and starting it when it does not run.

use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use std::{env, thread};

use extilon_proto::{ConnectError, Connection};

/// How long the daemon may take to start.
const PATIENCE: Duration = Duration::from_secs(5);

/// Connects to the daemon at `socket`, and starts it if necessary.
///
/// # Errors
///
/// Fails if it does not start, or is not one to talk to.
pub fn connect(socket: &Path) -> Result<Connection, ConnectError> {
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
    let child = child.map_err(|error| {
        let text = format!("{} does not start: {error}", program.display());
        ConnectError::Io(io::Error::other(text))
    })?;
    // It does not end before its window does, but whoever started it must not
    // be left with a zombie when it does.
    Ok(child)
}

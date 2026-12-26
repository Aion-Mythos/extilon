// SPDX-License-Identifier: GPL-3.0-or-later
//! The sessions of the daemon, as a file. The daemon writes it whenever they
//! change, so that after a reboot their tabs and panes can start again in the
//! same directories. The programs that ran in them cannot.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use extilon_layout::Layout;
use serde::{Deserialize, Serialize};

use crate::{HELLO_LEN, Start, VERSION, check_hello, hello};

/// A session of the daemon, as far as it can be started again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    /// Its name.
    pub name: String,
    /// Its tabs, from left to right, with the directory of every shell.
    pub tabs: Vec<Layout<Start>>,
    /// The tab that was in front.
    pub current: usize,
}

/// Where the daemon at `socket` keeps its sessions. That at the usual socket
/// keeps them in `$XDG_STATE_HOME/extilon/sessions`, or the same in
/// `~/.local/state`, and any other one beside its socket.
///
/// # Errors
///
/// Fails if neither `XDG_STATE_HOME` nor `HOME` is set.
pub fn file_for(socket: &Path) -> io::Result<PathBuf> {
    if crate::path().is_ok_and(|usual| usual == socket) {
        file()
    } else {
        Ok(socket.with_extension("saved"))
    }
}

/// `$XDG_STATE_HOME/extilon/sessions`, or the same in `~/.local/state`.
///
/// # Errors
///
/// Fails if neither `XDG_STATE_HOME` nor `HOME` is set.
pub fn file() -> io::Result<PathBuf> {
    let absolute = |name| std::env::var_os(name).map(PathBuf::from).filter(|dir| dir.is_absolute());
    let dir = absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .ok_or_else(|| io::Error::other("neither XDG_STATE_HOME nor HOME is set"))?;
    Ok(dir.join("extilon/sessions"))
}

/// The saved sessions. A missing file, or one from another version, has none.
pub fn load(path: &Path) -> Vec<Saved> {
    let Ok(bytes) = fs::read(path) else { return Vec::new() };
    let Some((head, body)) = bytes.split_first_chunk::<HELLO_LEN>() else { return Vec::new() };
    if check_hello(head).is_err() {
        return Vec::new();
    }
    postcard::from_bytes(body).unwrap_or_default()
}

/// Replaces the saved sessions.
///
/// # Errors
///
/// Fails if the file cannot be written.
pub fn store(path: &Path, sessions: &[Saved]) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut bytes = hello(VERSION).to_vec();
    bytes.extend(postcard::to_stdvec(sessions).map_err(io::Error::other)?);
    // Written beside it first, so that a crash cannot leave half a file.
    let new = path.with_extension("new");
    fs::write(&new, bytes)?;
    fs::rename(new, path)
}

#[cfg(test)]
mod tests {
    use extilon_layout::Axis;

    use super::*;

    #[test]
    fn sessions_survive_the_file() {
        let dir = std::env::temp_dir().join(format!("extilon-saved-{}", std::process::id()));
        let file = dir.join("extilon/sessions");
        assert_eq!(load(&file), Vec::new());
        let pane = |cwd: &str| Layout::Pane(Start { cwd: Some(cwd.into()), command: None });
        let sessions = vec![Saved {
            name: "work".into(),
            tabs: vec![pane("/"), Layout::split(Axis::Right, 0.3, pane("/tmp"), pane("/home"))],
            current: 1,
        }];
        store(&file, &sessions).expect("writes");
        assert_eq!(load(&file), sessions);
        fs::write(&file, b"extilon\0\x00\x00\x00\x00rest").expect("writes");
        assert_eq!(load(&file), Vec::new(), "another version");
        fs::remove_dir_all(dir).expect("cleans up");
    }
}

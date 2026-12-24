// SPDX-License-Identifier: GPL-3.0-or-later
//! Notices when a configuration file changes.

use std::collections::BTreeSet;
use std::io;
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::thread;

use rustix::event::{PollFd, PollFlags, Timespec, poll};
use rustix::fs::inotify::{self, CreateFlags, WatchFlags};

/// Saving a file causes several events. The callback runs once it has been
/// quiet for this long.
const QUIET: Timespec = Timespec { tv_sec: 0, tv_nsec: 50_000_000 };

/// Calls `changed` on a thread of its own whenever a file in `dir` or its
/// `themes` changes.
///
/// # Errors
///
/// Fails if the kernel gives out no more watches.
pub fn watch(dir: PathBuf, mut changed: impl FnMut() + Send + 'static) -> io::Result<()> {
    let inotify = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
    add_watches(&inotify, &dir);
    thread::Builder::new().name("config-watch".into()).spawn(move || {
        while wait(&inotify, None) {
            drain(&inotify);
            while wait(&inotify, Some(&QUIET)) {
                drain(&inotify);
            }
            // A file may have become a link to somewhere else.
            add_watches(&inotify, &dir);
            changed();
        }
    })?;
    Ok(())
}

/// Watches directories rather than files, because most editors save by
/// replacing the file, and a watch would stay with the old one.
fn add_watches(inotify: &OwnedFd, dir: &Path) {
    let events = WatchFlags::CLOSE_WRITE
        | WatchFlags::CREATE
        | WatchFlags::DELETE
        | WatchFlags::MOVED_FROM
        | WatchFlags::MOVED_TO;
    for place in places(dir) {
        // Watching a directory twice only updates the first watch. One that
        // does not exist cannot be watched, and that is fine.
        let _ = inotify::add_watch(inotify, &place, events | WatchFlags::ONLYDIR);
    }
}

/// The two directories, and those that hold the real files if some of them are
/// links, as they are for people who keep their configuration in Git.
fn places(dir: &Path) -> BTreeSet<PathBuf> {
    let mut places = BTreeSet::from([dir.to_owned(), dir.join("themes")]);
    for place in places.clone() {
        for entry in place.read_dir().into_iter().flatten().flatten() {
            if entry.file_type().is_ok_and(|kind| kind.is_symlink())
                && let Ok(target) = entry.path().canonicalize()
                && let Some(parent) = target.parent()
            {
                places.insert(parent.to_owned());
            }
        }
    }
    places
}

/// Waits for an event. Returns false on a timeout.
fn wait(inotify: &OwnedFd, timeout: Option<&Timespec>) -> bool {
    loop {
        match poll(&mut [PollFd::new(inotify, PollFlags::IN)], timeout) {
            Ok(count) => return count > 0,
            Err(rustix::io::Errno::INTR) => {}
            Err(_) => return false,
        }
    }
}

/// Throws the events away. Which file changed does not matter, since loading
/// everything again takes less than a millisecond.
fn drain(inotify: &OwnedFd) {
    let mut buffer = [0; 4096];
    while rustix::io::read(inotify, &mut buffer).is_ok_and(|count| count > 0) {}
}

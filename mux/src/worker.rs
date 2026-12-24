// SPDX-License-Identifier: GPL-3.0-or-later
//! Measures processes on a thread of its own, because reading hundreds of
//! files in `/proc` would hold up what the user types.

use std::io::{self, PipeReader, PipeWriter, Read, Write};
use std::os::fd::{AsFd, BorrowedFd};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use extilon_procwatch::{Snapshot, Watcher};
use extilon_proto::PaneId;

use crate::client::ClientId;

/// A pane to measure, and who wants to know.
pub(crate) struct Job {
    pub client: ClientId,
    pub pane: PaneId,
    pub watcher: Arc<Mutex<Watcher>>,
    /// The process group in the foreground.
    pub foreground: Option<i32>,
}

pub(crate) struct Worker {
    jobs: Sender<Job>,
    results: Receiver<(ClientId, PaneId, Snapshot)>,
    /// Gets a byte for every result, because `poll` cannot wait for a channel.
    wake: PipeReader,
}

impl Worker {
    pub(crate) fn start() -> io::Result<Self> {
        let (wake, ring) = io::pipe()?;
        let (jobs, queue) = mpsc::channel();
        let (sender, results) = mpsc::channel();
        thread::Builder::new()
            .name("processes".into())
            .spawn(move || work(&queue, &sender, ring))?;
        Ok(Self { jobs, results, wake })
    }

    pub(crate) fn measure(&self, job: Job) {
        // Fails only if the thread has panicked. Then there are no meters, and
        // everything else still works.
        let _ = self.jobs.send(job);
    }

    /// What to wait for before calling [`Self::take_results`].
    pub(crate) fn wake_fd(&self) -> BorrowedFd<'_> {
        self.wake.as_fd()
    }

    /// Everything measured since the last call.
    pub(crate) fn take_results(&mut self) -> Vec<(ClientId, PaneId, Snapshot)> {
        // One read is enough: what does not fit wakes the loop up again.
        let _ = self.wake.read(&mut [0; 64]);
        self.results.try_iter().collect()
    }
}

/// Runs until the daemon drops its end of the channel.
fn work(
    queue: &Receiver<Job>,
    results: &Sender<(ClientId, PaneId, Snapshot)>,
    mut ring: PipeWriter,
) {
    for Job { client, pane, watcher, foreground } in queue {
        let mut watcher = watcher.lock().unwrap_or_else(PoisonError::into_inner);
        let snapshot = watcher.measure(foreground);
        if results.send((client, pane, snapshot)).is_err() || ring.write_all(&[0]).is_err() {
            return;
        }
    }
}

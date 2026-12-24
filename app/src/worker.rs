// SPDX-License-Identifier: GPL-3.0-or-later
//! A thread for work that must not hold up the window, such as reading
//! hundreds of files in `/proc`. All tabs share it, so jobs never pile up on
//! more than one processor core.

use std::sync::LazyLock;
use std::sync::mpsc::{self, Sender};
use std::thread;

type Job = Box<dyn FnOnce() + Send>;

static JOBS: LazyLock<Sender<Job>> = LazyLock::new(|| {
    let (sender, jobs) = mpsc::channel::<Job>();
    let started = thread::Builder::new().name("worker".into()).spawn(move || {
        for job in jobs {
            job();
        }
    });
    if let Err(error) = started {
        eprintln!("extilon: tabs show no processes: {error}");
    }
    sender
});

/// Runs a job after those that are already waiting.
pub(crate) fn run(job: impl FnOnce() + Send + 'static) {
    // Fails only if the thread did not start, which was reported above.
    let _ = JOBS.send(Box::new(job));
}

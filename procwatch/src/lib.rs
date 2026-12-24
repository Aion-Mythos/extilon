// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads `/proc` and `/sys`. Knows nothing about windows or terminals.
//!
//! * [`Watcher`] measures the processes below a shell: how much they use,
//!   which ports they listen on, and whether one runs as root.
//! * [`risk`] tells whether closing a shell would interrupt something
//!   important.
//! * [`System`] describes the computer for the fetch.
//!
//! Everything here can fail at any moment, because processes end while they
//! are being read. A process that cannot be read is treated as gone.

mod danger;
mod net;
mod process;
mod system;
mod watcher;

pub use danger::risk;
pub use net::Listener;
pub use process::Process;
pub use system::{Disk, System};
pub use watcher::{Node, Snapshot, Usage, Watcher, stop_order};

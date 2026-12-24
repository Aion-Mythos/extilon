// SPDX-License-Identifier: GPL-3.0-or-later
//! `extilon-mux`, the daemon behind the windows of Extilon.
//!
//! It owns every shell with its terminal, so nothing is lost when a window
//! closes or crashes. Windows connect, get a copy of what is on the screen, and
//! then every change.
//!
//! * `server.rs` waits for whatever comes next, from shells and windows alike,
//!   and carries out what the windows ask for.
//! * `session.rs` keeps the sessions with their tabs. It is only data.
//! * `pane.rs` is one shell with its terminal.
//! * `client.rs` is the daemon's end of one connection.
//! * `worker.rs` reads `/proc` on a thread of its own.
//!
//! Apart from that thread everything happens on one, so there are no locks and
//! nothing can happen halfway through something else. The rule that makes this
//! work: nothing in it may wait. All reading and writing is non-blocking.
//!
//! Sessions live as long as the daemon does. If they should ever outlive it,
//! [`session::Session`] is what has to be saved: it can be serialized, and a new
//! pane is started from a [`extilon_proto::Start`] anyway.

mod client;
mod pane;
mod server;
mod session;
mod worker;

pub use server::Server;

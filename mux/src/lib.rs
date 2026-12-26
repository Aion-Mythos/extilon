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
//! * `connect.rs` finds the daemon, and starts it.
//!
//! A window that does not keep its shells runs a [`Server`] of its own, on an
//! abstract socket that ends with the window. When the user decides to keep
//! the session after all, that server hands every shell over to the daemon:
//! the master ends of the PTYs travel through the socket, and the terminals as
//! data.
//!
//! Apart from that thread everything happens on one, so there are no locks and
//! nothing can happen halfway through something else. The rule that makes this
//! work: nothing in it may wait. All reading and writing is non-blocking.
//!
//! Sessions live as long as the daemon does. Their layouts are written to a
//! file, so that after a reboot their shells can start again in the same
//! directories.

mod client;
mod connect;
mod pane;
mod server;
mod session;
mod worker;

pub use connect::connect;
pub use server::Server;

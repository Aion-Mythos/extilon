// SPDX-License-Identifier: GPL-3.0-or-later
//! What `extilon-mux` and its windows say to each other.
//!
//! The daemon `extilon-mux` owns every shell. A window connects to it through
//! a Unix socket, tells it what the user types, and gets back what to draw.
//!
//! * `message.rs` has every message.
//! * `frame.rs` turns messages into bytes and back.
//! * `socket.rs` says where the socket is and who may use it.
//! * `saved.rs` keeps the layouts of the daemon's sessions on disk, so that
//!   they can start again after a reboot.
//!
//! A connection starts with a greeting from both sides that contains
//! [`VERSION`], so that programs of different versions do not talk past each
//! other. Everything after it is a message, with its length in front.
//!
//! Nothing here depends on the socket being local, or on the other side being
//! a window. A text-mode client for use over SSH could speak the same messages.

mod frame;
mod message;
pub mod saved;
mod socket;

pub use frame::{Decoder, FrameError, encode};
pub use message::{
    Adopted, Named, NextShell, PaneId, PaneSize, Session, SessionInfo, Settings, Start, Tab, TabId,
    Target, ToDaemon, ToWindow,
};
pub use socket::{
    ConnectError, Connection, HELLO_LEN, abstract_name, check_hello, connect, hello, is_same_user,
    path,
};

/// Version of the messages. It goes up with every change to them, because the
/// format has no names or types that an older program could skip.
pub const VERSION: u32 = 3;

// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the socket is, who may use it, and the start of a connection.

use std::io::{self, IoSlice, Read, Write};
use std::mem::MaybeUninit;
use std::os::fd::BorrowedFd;
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr, UnixStream};
use std::path::{Path, PathBuf};
use std::{env, fmt};

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::{Decoder, VERSION, encode};

/// Says that this is Extilon at all. These bytes and the version after them
/// must never change, or programs of different versions could not even find
/// out that they are.
const MAGIC: &[u8; 8] = b"extilon\0";
/// Length of a greeting.
pub const HELLO_LEN: usize = 12;

/// The greeting that both sides send first.
pub fn hello(version: u32) -> [u8; HELLO_LEN] {
    let mut bytes = [0; HELLO_LEN];
    bytes[..8].copy_from_slice(MAGIC);
    bytes[8..].copy_from_slice(&version.to_le_bytes());
    bytes
}

/// Checks the greeting of the other side.
///
/// # Errors
///
/// Fails if it is not Extilon, or if its version is not [`VERSION`].
pub fn check_hello(bytes: &[u8; HELLO_LEN]) -> Result<(), ConnectError> {
    let (magic, version) = bytes.split_at(8);
    if magic != MAGIC {
        return Err(ConnectError::Stranger);
    }
    let version = version.iter().rev().fold(0, |sum, byte| sum << 8 | u32::from(*byte));
    if version == VERSION { Ok(()) } else { Err(ConnectError::Version(version)) }
}

/// The path of the socket: `$XDG_RUNTIME_DIR/extilon/mux.sock`.
///
/// # Errors
///
/// Fails if `XDG_RUNTIME_DIR` is not set. There is no other place that only
/// the user can write to and that is gone after the last logout.
pub fn path() -> io::Result<PathBuf> {
    let dir = env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|dir| dir.is_absolute());
    let dir = dir.ok_or_else(|| io::Error::other("XDG_RUNTIME_DIR is not set"))?;
    Ok(dir.join("extilon/mux.sock"))
}

/// Connects to a socket. A path that starts with `@` names a socket in the
/// abstract namespace of Linux, which needs no file and is gone with its
/// process. Windows that keep their shells to themselves listen there.
///
/// # Errors
///
/// Fails if nobody listens.
pub fn connect(path: &Path) -> io::Result<UnixStream> {
    match abstract_name(path) {
        Some(name) => UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?),
        None => UnixStream::connect(path),
    }
}

/// The name of an abstract socket, without its `@`.
pub fn abstract_name(path: &Path) -> Option<&[u8]> {
    path.as_os_str().as_encoded_bytes().strip_prefix(b"@")
}

/// Whether the program at the other end belongs to the same user.
///
/// The permissions of the socket already keep others out. This check still
/// holds if somebody changes them.
pub fn is_same_user(stream: &UnixStream) -> bool {
    rustix::net::sockopt::socket_peercred(stream)
        .is_ok_and(|peer| peer.uid == rustix::process::getuid())
}

/// Why there is no connection.
#[derive(Debug)]
pub enum ConnectError {
    /// Nobody listens.
    NotRunning,
    /// The daemon has another version, which is given.
    Version(u32),
    /// The other side is not the user's own daemon.
    Stranger,
    /// Something else went wrong.
    Io(io::Error),
}

impl fmt::Display for ConnectError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotRunning => write!(f, "extilon-mux is not running"),
            Self::Version(version) => write!(
                f,
                "the extilon-mux that is running speaks version {version} of the protocol, but \
                 this program needs version {VERSION}. Close its sessions with the old version, \
                 or end them all with \"pkill extilon-mux\", and start again"
            ),
            Self::Stranger => write!(f, "the program at the socket is not your extilon-mux"),
            Self::Io(error) => write!(f, "cannot talk to extilon-mux: {error}"),
        }
    }
}

impl std::error::Error for ConnectError {}

impl From<io::Error> for ConnectError {
    fn from(error: io::Error) -> Self {
        match error.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => Self::NotRunning,
            // The daemon hung up, because its last session ended just now.
            io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe => Self::NotRunning,
            _ => Self::Io(error),
        }
    }
}

/// The window's end of a connection. Reading and writing wait until they can.
#[derive(Debug)]
pub struct Connection {
    stream: UnixStream,
    decoder: Decoder,
    buffer: Vec<u8>,
}

impl Connection {
    /// Connects to a daemon that is already running.
    ///
    /// # Errors
    ///
    /// Fails if there is none, or if it is not one to talk to.
    pub fn open(path: &Path) -> Result<Self, ConnectError> {
        let mut stream = connect(path)?;
        if !is_same_user(&stream) {
            return Err(ConnectError::Stranger);
        }
        stream.write_all(&hello(VERSION))?;
        let mut answer = [0; HELLO_LEN];
        stream.read_exact(&mut answer)?;
        check_hello(&answer)?;
        Ok(Self { stream, decoder: Decoder::default(), buffer: vec![0; 64 * 1024] })
    }

    /// A second handle, to send from one thread and receive on another.
    ///
    /// # Errors
    ///
    /// Fails if the process has run out of file descriptors.
    pub fn sender(&self) -> io::Result<UnixStream> {
        self.stream.try_clone()
    }

    /// Sends a message.
    ///
    /// # Errors
    ///
    /// Fails if the daemon is gone.
    pub fn send(&mut self, message: &impl Serialize) -> io::Result<()> {
        self.stream.write_all(&encode(message))
    }

    /// Sends a message together with file descriptors, which the other side
    /// gets as its own.
    ///
    /// # Errors
    ///
    /// Fails if the daemon is gone, or there are too many to send at once.
    pub fn send_with_fds(
        &mut self,
        message: &impl Serialize,
        fds: &[BorrowedFd<'_>],
    ) -> io::Result<()> {
        use rustix::net::{SendAncillaryBuffer, SendAncillaryMessage, SendFlags, sendmsg};
        let bytes = encode(message);
        let mut space = vec![MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(fds.len()))];
        let mut control = SendAncillaryBuffer::new(&mut space);
        if !control.push(SendAncillaryMessage::ScmRights(fds)) {
            return Err(io::Error::other("too many file descriptors for one message"));
        }
        // The descriptors arrive with the first byte. The rest is plain data.
        let sent = loop {
            match sendmsg(&self.stream, &[IoSlice::new(&bytes)], &mut control, SendFlags::empty()) {
                Ok(sent) => break sent,
                Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
        };
        self.stream.write_all(&bytes[sent..])
    }

    /// Waits for the next message.
    ///
    /// # Errors
    ///
    /// Fails if the daemon is gone or sends nonsense.
    pub fn receive<M: DeserializeOwned>(&mut self) -> io::Result<M> {
        loop {
            if let Some(message) = self.decoder.next_message().map_err(io::Error::other)? {
                return Ok(message);
            }
            match self.stream.read(&mut self.buffer)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                count => self.decoder.push(&self.buffer[..count]),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_same_version_is_accepted() {
        assert!(check_hello(&hello(VERSION)).is_ok());
        assert!(
            matches!(check_hello(&hello(VERSION + 1)), Err(ConnectError::Version(v)) if v == VERSION + 1)
        );
        assert!(matches!(check_hello(b"GET / HTTP/1"), Err(ConnectError::Stranger)));
        let message = ConnectError::Version(7).to_string();
        assert!(message.contains("version 7") && message.contains("pkill"), "{message}");
    }

    #[test]
    fn the_greeting_never_changes() {
        assert_eq!(&hello(0x0403_0201), b"extilon\0\x01\x02\x03\x04");
    }

    #[test]
    fn a_socket_of_the_same_user_is_recognised() {
        let (one, _other) = UnixStream::pair().expect("sockets");
        assert!(is_same_user(&one));
    }

    #[test]
    fn nobody_at_the_socket_means_not_running() {
        let missing = Connection::open(Path::new("/nonexistent/mux.sock"));
        assert!(matches!(missing, Err(ConnectError::NotRunning)));
    }
}

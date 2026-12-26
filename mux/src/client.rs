// SPDX-License-Identifier: GPL-3.0-or-later
//! The daemon's end of one connection.

use std::collections::{BTreeMap, VecDeque};
use std::io::{self, IoSliceMut, Write};
use std::mem::MaybeUninit;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

use extilon_core::terminal::{Mirror, Terminal};
use extilon_proto::{
    Decoder, HELLO_LEN, PaneId, ToDaemon, ToWindow, VERSION, check_hello, encode, hello,
};

/// Names a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct ClientId(pub u32);

/// Shortest time between two updates of the same pane. The first change after
/// a pause goes out at once, so typing never waits for this. It only keeps a
/// program that prints without a break from being drawn a thousand times per
/// frame.
const PACE: Duration = Duration::from_millis(2);

/// The most file descriptors that one message can bring, which is the limit
/// of the kernel.
const MAX_FDS: usize = 253;

/// What a window has seen of a pane.
#[derive(Default)]
struct View {
    mirror: Mirror,
    /// Whether there may be something it has not seen.
    changed: bool,
    updated: Option<Instant>,
}

pub(crate) struct Client {
    stream: UnixStream,
    /// The greeting, until it is complete.
    greeting: Vec<u8>,
    decoder: Decoder,
    /// Bytes that the socket did not take yet.
    unsent: Vec<u8>,
    /// The name of the session it shows.
    pub session: Option<String>,
    views: BTreeMap<PaneId, View>,
    /// Hang up as soon as everything is sent.
    pub closing: bool,
    /// File descriptors that came along with messages, for `Adopt`.
    fds: VecDeque<OwnedFd>,
}

impl Client {
    pub(crate) fn new(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            greeting: Vec::new(),
            decoder: Decoder::default(),
            unsent: hello(VERSION).to_vec(),
            session: None,
            views: BTreeMap::new(),
            closing: false,
            fds: VecDeque::new(),
        })
    }

    pub(crate) fn stream(&self) -> &UnixStream {
        &self.stream
    }

    /// Reads what has arrived. An error means that the connection is over.
    pub(crate) fn receive(&mut self, buffer: &mut [u8]) -> io::Result<Vec<ToDaemon>> {
        let count = match self.read(buffer) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => count,
            Err(error) if is_temporary(&error) => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let mut bytes = &buffer[..count];
        if self.greeting.len() < HELLO_LEN {
            let missing = bytes.len().min(HELLO_LEN - self.greeting.len());
            self.greeting.extend_from_slice(&bytes[..missing]);
            bytes = &bytes[missing..];
            let Ok(greeting) = self.greeting.as_slice().try_into() else { return Ok(Vec::new()) };
            if check_hello(greeting).is_err() {
                // Our own greeting tells the other side what is wrong.
                self.closing = true;
            }
        }
        if self.closing {
            return Ok(Vec::new());
        }
        self.decoder.push(bytes);
        let mut messages = Vec::new();
        while let Some(message) = self.decoder.next_message().map_err(io::Error::other)? {
            messages.push(message);
        }
        Ok(messages)
    }

    /// Reads like `read`, and keeps the file descriptors that come along.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        use rustix::net::{RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, recvmsg};
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(MAX_FDS))];
        let mut control = RecvAncillaryBuffer::new(&mut space);
        let flags = RecvFlags::CMSG_CLOEXEC | RecvFlags::DONTWAIT;
        let received = recvmsg(&self.stream, &mut [IoSliceMut::new(buffer)], &mut control, flags);
        for message in control.drain() {
            if let RecvAncillaryMessage::ScmRights(fds) = message {
                self.fds.extend(fds);
            }
        }
        Ok(received?.bytes)
    }

    /// The file descriptors that came along with a message, oldest first.
    pub(crate) fn take_fds(&mut self, count: usize) -> Option<Vec<OwnedFd>> {
        (self.fds.len() >= count).then(|| self.fds.drain(..count).collect())
    }

    pub(crate) fn send(&mut self, message: &ToWindow) {
        self.unsent.extend(encode(message));
    }

    pub(crate) fn has_unsent(&self) -> bool {
        !self.unsent.is_empty()
    }

    /// Writes as much as the socket takes. An error means that the connection
    /// is over.
    pub(crate) fn flush(&mut self) -> io::Result<()> {
        flush(&mut self.unsent, |bytes| (&self.stream).write(bytes))
    }

    // --- What it shows --------------------------------------------------------

    /// Starts over with another session.
    pub(crate) fn attach(&mut self, session: &str, panes: &[PaneId]) {
        self.session = Some(session.to_owned());
        self.views.clear();
        panes.iter().for_each(|pane| self.mark(*pane));
    }

    /// Notes that something in a pane has changed.
    pub(crate) fn mark(&mut self, pane: PaneId) {
        self.views.entry(pane).or_default().changed = true;
    }

    pub(crate) fn forget(&mut self, pane: PaneId) {
        self.views.remove(&pane);
    }

    /// The panes that need an update, unless the window is still busy with the
    /// last ones. What changes meanwhile is then combined into a single update,
    /// so a slow window falls behind in frames, but never in time.
    pub(crate) fn changed_panes(&self) -> Vec<PaneId> {
        if self.has_unsent() {
            return Vec::new();
        }
        let changed = self.views.iter().filter(|(_, view)| view.changed);
        changed.map(|(pane, _)| *pane).collect()
    }

    /// Sends what has changed in a pane. Returns how long to wait before it
    /// makes sense to try again, or `None` if nothing is left to send.
    pub(crate) fn update(&mut self, pane: PaneId, terminal: &Terminal) -> Option<Duration> {
        let view = self.views.get_mut(&pane)?;
        let since = view.updated.map_or(PACE, |updated| updated.elapsed());
        if since < PACE {
            return Some(PACE - since);
        }
        if terminal.is_synchronizing() {
            // The end of the frame wakes us up. This is for programs that
            // never send it.
            return Some(Duration::from_millis(50));
        }
        let Some(update) = view.mirror.update(terminal) else {
            view.changed = false;
            return None;
        };
        view.updated = Some(Instant::now());
        self.send(&ToWindow::Update { pane, update });
        Some(PACE)
    }
}

/// Writes from the front of `unsent` until nothing is left or `write` would
/// have to wait.
pub(crate) fn flush(
    unsent: &mut Vec<u8>,
    mut write: impl FnMut(&[u8]) -> io::Result<usize>,
) -> io::Result<()> {
    let mut done = 0;
    let result = loop {
        if done == unsent.len() {
            break Ok(());
        }
        match write(&unsent[done..]) {
            Ok(count) => done += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) if is_temporary(&error) => break Ok(()),
            Err(error) => break Err(error),
        }
    };
    unsent.drain(..done);
    result
}

fn is_temporary(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}

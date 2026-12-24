// SPDX-License-Identifier: GPL-3.0-or-later
//! Messages as bytes.
//!
//! A socket carries a stream of bytes without borders, so every message has
//! its length in front: four bytes, the lowest first. The message itself is in
//! the compact format of `postcard`, which does not describe itself. That is
//! why the version of both sides has to match.

use std::fmt;

use serde::Serialize;
use serde::de::DeserializeOwned;

const LENGTH: usize = 4;
/// Longer messages are taken for a mistake. The longest real ones, a large
/// paste or a screen full of colours, stay far below.
const MAX_LEN: usize = 256 << 20;

/// The bytes do not make sense, which cannot be repaired.
#[derive(Debug, PartialEq, Eq)]
pub struct FrameError(String);

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a message is damaged: {}", self.0)
    }
}

impl std::error::Error for FrameError {}

/// Turns a message into bytes, with its length in front.
///
/// # Panics
///
/// Not for the messages of this crate: only types without a known length can
/// fail, and there are none.
pub fn encode(message: &impl Serialize) -> Vec<u8> {
    let mut bytes = postcard::to_extend(message, vec![0; LENGTH]).expect("all lengths are known");
    let length = u32::try_from(bytes.len() - LENGTH).unwrap_or(u32::MAX);
    bytes[..LENGTH].copy_from_slice(&length.to_le_bytes());
    bytes
}

/// Puts messages back together from whatever pieces arrive.
#[derive(Debug, Default)]
pub struct Decoder {
    bytes: Vec<u8>,
    /// How many of them are done with. Removing them all at once, when the
    /// next ones arrive, saves moving the rest for every message.
    used: usize,
}

impl Decoder {
    /// Adds bytes from the socket.
    pub fn push(&mut self, bytes: &[u8]) {
        self.bytes.drain(..self.used);
        self.used = 0;
        self.bytes.extend_from_slice(bytes);
    }

    /// The next message, or `None` if it has not arrived completely.
    ///
    /// # Errors
    ///
    /// Fails if the bytes are not a message of this type.
    pub fn next_message<M: DeserializeOwned>(&mut self) -> Result<Option<M>, FrameError> {
        let rest = &self.bytes[self.used..];
        let Some((length, rest)) = rest.split_first_chunk::<LENGTH>() else { return Ok(None) };
        let length = u32::from_le_bytes(*length) as usize;
        if length > MAX_LEN {
            return Err(FrameError(format!("{length} bytes are too many")));
        }
        let Some(body) = rest.get(..length) else { return Ok(None) };
        let message = postcard::from_bytes(body).map_err(|error| FrameError(error.to_string()))?;
        self.used += LENGTH + length;
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_arrive_whole_however_they_are_cut() {
        let sent: Vec<String> = (0..20).map(|n| "x".repeat(n * 7)).collect();
        let stream: Vec<u8> = sent.iter().flat_map(encode).collect();
        for size in [1, 2, 3, 5, 64, stream.len()] {
            let mut decoder = Decoder::default();
            let mut received = Vec::new();
            for piece in stream.chunks(size) {
                decoder.push(piece);
                while let Some(message) = decoder.next_message::<String>().expect("valid") {
                    received.push(message);
                }
            }
            assert_eq!(received, sent, "in pieces of {size}");
        }
    }

    #[test]
    fn nonsense_is_an_error_and_not_a_huge_allocation() {
        let mut decoder = Decoder::default();
        decoder.push(&[0xff; 8]);
        assert!(decoder.next_message::<String>().is_err());
        let mut decoder = Decoder::default();
        // A string that claims to be longer than the message.
        decoder.push(&[2, 0, 0, 0, 100, b'x']);
        assert!(decoder.next_message::<String>().is_err());
    }
}

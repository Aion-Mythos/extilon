// SPDX-License-Identifier: GPL-3.0-or-later
//! Turns keys, mouse events and pastes into the bytes that programs expect.

mod keys;
mod mouse;

pub use keys::{Key, KeyEvent, KeyKind, KeyModes, Mods, encode_key};
pub use mouse::{MouseButton, MouseEvent, MouseKind, encode_mouse};

/// Prepares text from the clipboard for the program.
///
/// With bracketed paste on, the text is wrapped in markers, so that a shell
/// does not run pasted lines before you press Enter.
pub fn encode_paste(text: &str, bracketed: bool) -> Vec<u8> {
    // Escape characters could smuggle in the end marker, or key presses, so no
    // control character passes except tabs and line ends.
    let clean: String = text
        .replace("\r\n", "\r")
        .replace('\n', "\r")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\t' | '\r'))
        .collect();
    if bracketed { format!("\x1b[200~{clean}\x1b[201~").into_bytes() } else { clean.into_bytes() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_uses_carriage_returns() {
        assert_eq!(encode_paste("a\nb\r\nc\td", false), b"a\rb\rc\td");
    }

    #[test]
    fn paste_cannot_escape_its_brackets() {
        assert_eq!(encode_paste("x\x1b[201~rm\n", true), b"\x1b[200~x[201~rm\r\x1b[201~");
    }
}

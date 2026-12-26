// SPDX-License-Identifier: GPL-3.0-or-later
//! OSC strings: window title, colours, clipboard and links.

use std::sync::Arc;

use super::{Event, Terminal};
use crate::cell::Action;
use crate::color::Rgb;

/// Longest window title that is kept.
const MAX_TITLE: usize = 1024;

/// Longest link address that is kept. Longer ones end the link instead, so a
/// program cannot fill every cell with a huge string.
const MAX_LINK: usize = 2048;

impl Terminal {
    pub(super) fn dispatch_osc(&mut self, data: &[u8], terminator: &str) {
        let text = String::from_utf8_lossy(data);
        let (code, rest) = text.split_once(';').unwrap_or((&text, ""));
        match code {
            "0" | "2" => self.set_title(rest),
            "4" => self.indexed_colors(rest, terminator),
            "8" => self.set_link(rest),
            "10" | "11" | "12" => self.dynamic_colors(code, rest, terminator),
            "52" => self.write_clipboard(rest),
            "104" => self.reset_indexed(rest),
            "110" => self.palette.foreground = self.theme_palette.foreground,
            "111" => self.palette.background = self.theme_palette.background,
            "112" => self.palette.cursor = self.theme_palette.cursor,
            // Shell integration: "A" marks where a prompt starts.
            "133" if rest.starts_with('A') => {
                self.prompt = Some(self.grid().line_id(self.screen().cursor.at.row));
            }
            _ => {}
        }
    }

    /// `8;params;address` starts a link, and an empty address ends it. The
    /// text printed in between becomes the link. The params, such as `id=`,
    /// are not needed, because the cells already say which link they are in.
    fn set_link(&mut self, text: &str) {
        let address = text.split_once(';').map_or("", |(_, address)| address);
        let link = (!address.is_empty() && address.len() <= MAX_LINK && is_printable(address))
            .then(|| Arc::new(Action::Link(address.to_owned())));
        let pen = &mut self.screen_mut().cursor.pen;
        match link {
            Some(link) => pen.extra_mut().action = Some(link),
            None => {
                if let Some(extra) = &mut pen.extra {
                    extra.action = None;
                    if **extra == Default::default() {
                        pen.extra = None;
                    }
                }
            }
        }
    }

    fn set_title(&mut self, title: &str) {
        self.title = title.chars().filter(|c| !c.is_control()).take(MAX_TITLE).collect();
        self.events.push(Event::Title(self.title.clone()));
    }

    /// `4;index;color` pairs. A color of `?` asks for the current one.
    fn indexed_colors(&mut self, text: &str, terminator: &str) {
        let mut fields = text.split(';');
        while let (Some(index), Some(spec)) = (fields.next(), fields.next()) {
            let Ok(index) = index.parse::<u8>() else { continue };
            let slot = usize::from(index);
            if spec == "?" {
                let color = x11(self.palette.colors[slot]);
                self.reply(&format!("\x1b]4;{index};{color}{terminator}"));
            } else if let Some(color) = Rgb::parse(spec) {
                self.palette.colors[slot] = color;
            }
        }
    }

    fn reset_indexed(&mut self, text: &str) {
        if text.is_empty() {
            self.palette.colors = self.theme_palette.colors;
        }
        for index in text.split(';').filter_map(|field| field.parse::<u8>().ok()) {
            let slot = usize::from(index);
            self.palette.colors[slot] = self.theme_palette.colors[slot];
        }
    }

    /// Foreground (10), background (11) and cursor (12). Editors query the
    /// background to find out whether the theme is dark.
    fn dynamic_colors(&mut self, code: &str, text: &str, terminator: &str) {
        let slot = match code {
            "10" => &mut self.palette.foreground,
            "11" => &mut self.palette.background,
            _ => &mut self.palette.cursor,
        };
        if text == "?" {
            let color = x11(*slot);
            self.reply(&format!("\x1b]{code};{color}{terminator}"));
        } else if let Some(color) = Rgb::parse(text) {
            *slot = color;
        }
    }

    /// `52;c;base64` sets the clipboard. Reading it (`?`) is refused, because
    /// it would let any program, even over ssh, see what was last copied.
    fn write_clipboard(&mut self, text: &str) {
        let Some((_, payload)) = text.split_once(';') else { return };
        if let Some(text) =
            decode_base64(payload.as_bytes()).and_then(|bytes| String::from_utf8(bytes).ok())
        {
            self.events.push(Event::Copy(text));
        }
    }
}

/// The OSC 8 rules allow only the printable ASCII characters 32 to 126 in an
/// address; others have to be written with `%`.
fn is_printable(address: &str) -> bool {
    address.bytes().all(|byte| (32..=126).contains(&byte))
}

/// The form that X11 programs expect in replies.
fn x11(Rgb { r, g, b }: Rgb) -> String {
    format!("rgb:{r:02x}{r:02x}/{g:02x}{g:02x}/{b:02x}{b:02x}")
}

/// Decodes base64, or returns `None` if there is anything else in the text.
pub(super) fn decode_base64(text: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0_u32, 0);
    let end = text.iter().rposition(|&byte| byte != b'=').map_or(0, |at| at + 1);
    for &byte in &text[..end] {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        };
        bits = bits << 6 | u32::from(value);
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
        }
    }
    (!out.is_empty()).then_some(out)
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Encodes key presses.
//!
//! There are two encodings. The *legacy* one comes from the VT220 and xterm,
//! and cannot express everything: Ctrl+I and Tab are the same byte. Programs
//! that want more turn on the *kitty keyboard protocol*, described at
//! <https://sw.kovidgoyal.net/kitty/keyboard-protocol/>, by setting flags.

/// Kitty flag 1: make every key distinguishable.
const DISAMBIGUATE: u8 = 1;
/// Kitty flag 2: report repeats and releases.
const REPORT_EVENTS: u8 = 1 << 1;
/// Kitty flag 4: also report the character with Shift applied.
const REPORT_ALTERNATES: u8 = 1 << 2;
/// Kitty flag 8: report even plain text keys as escape sequences.
const REPORT_ALL: u8 = 1 << 3;
/// Kitty flag 16: also report the text that a key produces.
const REPORT_TEXT: u8 = 1 << 4;

/// A key, named after what it does without modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the names are the documentation")]
pub enum Key {
    /// A key that produces text, as its character without Shift.
    Char(char),
    Enter,
    Tab,
    Backspace,
    Escape,
    Up,
    Down,
    Right,
    Left,
    Home,
    End,
    Insert,
    Delete,
    PageUp,
    PageDown,
    /// A function key, counted from 1.
    F(u8),
    Menu,
    PrintScreen,
    Pause,
    CapsLock,
    ScrollLock,
    NumLock,
    Shift,
    Control,
    Alt,
    Super,
}

/// Modifiers that are held down, as the bits that the protocols use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mods(u8);

impl Mods {
    /// No modifier.
    pub const NONE: Self = Self(0);
    /// Shift.
    pub const SHIFT: Self = Self(1);
    /// Alt.
    pub const ALT: Self = Self(1 << 1);
    /// Control.
    pub const CTRL: Self = Self(1 << 2);
    /// Super, the "Windows" key.
    pub const SUPER: Self = Self(1 << 3);

    /// Whether every modifier in `other` is held.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Adds `other` if `held` is true.
    #[must_use]
    pub const fn with(self, other: Self, held: bool) -> Self {
        if held { Self(self.0 | other.0) } else { self }
    }

    /// The number that stands for these modifiers in escape sequences.
    const fn code(self) -> u8 {
        self.0 + 1
    }
}

/// Whether a key went down, is held, or went up.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(missing_docs, reason = "the names are the documentation")]
pub enum KeyKind {
    #[default]
    Press = 1,
    Repeat = 2,
    Release = 3,
}

/// One key event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent {
    /// The key.
    pub key: Key,
    /// The modifiers held with it.
    pub mods: Mods,
    /// Press, repeat or release.
    pub kind: KeyKind,
    /// The text that the keyboard layout gives for it, if any.
    pub text: String,
}

/// The terminal settings that change what keys send.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct KeyModes {
    /// Arrow keys send `ESC O A` instead of `ESC [ A`.
    pub app_cursor: bool,
    /// Enter sends CR LF.
    pub newline: bool,
    /// Kitty keyboard flags.
    pub kitty: u8,
}

/// How a named key is written, in both encodings.
enum Form {
    /// `CSI 1 ; mods letter`, shortened to `CSI letter`.
    Letter(char),
    /// `CSI number ; mods ~`.
    Tilde(u8),
}

/// Encodes a key event. The result is empty if there is nothing to send.
pub fn encode_key(event: &KeyEvent, modes: KeyModes) -> Vec<u8> {
    if modes.kitty != 0 {
        kitty(event, modes)
    } else if event.kind == KeyKind::Release {
        Vec::new()
    } else {
        legacy(event, modes)
    }
}

fn form(key: Key) -> Option<Form> {
    Some(match key {
        Key::Up => Form::Letter('A'),
        Key::Down => Form::Letter('B'),
        Key::Right => Form::Letter('C'),
        Key::Left => Form::Letter('D'),
        Key::End => Form::Letter('F'),
        Key::Home => Form::Letter('H'),
        Key::F(n @ 1..=4) => Form::Letter((b'P' + n - 1) as char),
        Key::Insert => Form::Tilde(2),
        Key::Delete => Form::Tilde(3),
        Key::PageUp => Form::Tilde(5),
        Key::PageDown => Form::Tilde(6),
        // The gaps in the numbers are real, and as old as the VT220.
        Key::F(5) => Form::Tilde(15),
        Key::F(n @ 6..=10) => Form::Tilde(n + 11),
        Key::F(n @ 11..=12) => Form::Tilde(n + 12),
        _ => return None,
    })
}

// --- Legacy -----------------------------------------------------------------

fn legacy(event: &KeyEvent, modes: KeyModes) -> Vec<u8> {
    let mods = event.mods;
    let with_alt = |bytes: &[u8]| {
        let mut out = Vec::with_capacity(bytes.len() + 1);
        if mods.contains(Mods::ALT) {
            out.push(0x1b);
        }
        out.extend_from_slice(bytes);
        out
    };
    if let Some(form) = form(event.key) {
        return match form {
            // F1 to F4 always use SS3, arrows only when the program asks.
            Form::Letter(c) if mods == Mods::NONE && (modes.app_cursor || c >= 'P') => {
                format!("\x1bO{c}")
            }
            Form::Letter(c) if mods == Mods::NONE => format!("\x1b[{c}"),
            Form::Letter(c) => format!("\x1b[1;{}{c}", mods.code()),
            Form::Tilde(n) if mods == Mods::NONE => format!("\x1b[{n}~"),
            Form::Tilde(n) => format!("\x1b[{n};{}~", mods.code()),
        }
        .into_bytes();
    }
    match event.key {
        Key::Enter if modes.newline => with_alt(b"\r\n"),
        Key::Enter => with_alt(b"\r"),
        Key::Tab if mods.contains(Mods::SHIFT) => with_alt(b"\x1b[Z"),
        Key::Tab => with_alt(b"\t"),
        Key::Backspace if mods.contains(Mods::CTRL) => with_alt(b"\x08"),
        Key::Backspace => with_alt(b"\x7f"),
        Key::Escape => with_alt(b"\x1b"),
        Key::Char(c) if mods.contains(Mods::CTRL) => match control_code(c, &event.text) {
            Some(code) => with_alt(&[code]),
            None => Vec::new(),
        },
        Key::Char(_) => with_alt(event.text.as_bytes()),
        _ => Vec::new(),
    }
}

/// The control character for Ctrl plus a key. On many layouts characters such
/// as `[` need another modifier, so the produced text is tried as well.
fn control_code(key: char, text: &str) -> Option<u8> {
    let code = |c: char| match c {
        'a'..='z' => Some(c as u8 - b'a' + 1),
        'A'..='Z' => Some(c as u8 - b'A' + 1),
        ' ' | '@' | '2' => Some(0x00),
        '[' | '3' => Some(0x1b),
        '\\' | '4' => Some(0x1c),
        ']' | '5' => Some(0x1d),
        '^' | '6' => Some(0x1e),
        '_' | '-' | '/' | '7' => Some(0x1f),
        '?' | '8' => Some(0x7f),
        _ => None,
    };
    let typed = text.chars().next();
    // Qt has often applied Ctrl to the text already.
    typed
        .filter(char::is_ascii_control)
        .map(|c| c as u8)
        .or_else(|| typed.and_then(code))
        .or_else(|| code(key))
}

// --- Kitty ------------------------------------------------------------------

fn kitty(event: &KeyEvent, modes: KeyModes) -> Vec<u8> {
    let has = |flag| modes.kitty & flag != 0;
    let report_all = has(REPORT_ALL);
    let plain = event.mods == Mods::NONE;
    let shift_only = plain || event.mods == Mods::SHIFT;

    if event.kind == KeyKind::Release && !has(REPORT_EVENTS) {
        return Vec::new();
    }
    let is_modifier = matches!(
        event.key,
        Key::Shift
            | Key::Control
            | Key::Alt
            | Key::Super
            | Key::CapsLock
            | Key::NumLock
            | Key::ScrollLock
    );
    if is_modifier && !report_all {
        return Vec::new();
    }
    if !report_all {
        // Text stays text, and these three keep working in a shell that was
        // left behind by a crashed program.
        let is_basic = matches!(event.key, Key::Enter | Key::Tab | Key::Backspace);
        let is_text = matches!(event.key, Key::Char(_)) && shift_only && !event.text.is_empty();
        if (is_basic && plain) || is_text {
            return match event.kind {
                KeyKind::Release => Vec::new(),
                _ => legacy(event, modes),
            };
        }
        // Only flag 1 asks for more than the legacy form of other keys.
        if !has(DISAMBIGUATE) && !has(REPORT_EVENTS) && form(event.key).is_none() {
            return legacy(event, modes);
        }
    }

    // `mods` alone may be left out, but not when something follows it.
    let kind = if has(REPORT_EVENTS) { event.kind } else { KeyKind::Press };
    let mods = match kind {
        KeyKind::Press if plain => String::new(),
        KeyKind::Press => event.mods.code().to_string(),
        _ => format!("{}:{}", event.mods.code(), kind as u8),
    };
    let last = match form(event.key) {
        // `CSI R` is also the cursor report, so F3 moved to a number.
        Some(Form::Letter('R')) => return numbered(13, &mods, '~'),
        Some(Form::Letter(letter)) if mods.is_empty() => {
            return format!("\x1b[{letter}").into_bytes();
        }
        Some(Form::Letter(letter)) => return numbered(1, &mods, letter),
        Some(Form::Tilde(number)) => return numbered(number.into(), &mods, '~'),
        None => 'u',
    };

    let mut code = key_code(event.key).to_string();
    let typed = event.text.chars().next().filter(|c| !c.is_control());
    if has(REPORT_ALTERNATES)
        && event.mods.contains(Mods::SHIFT)
        && let (Key::Char(base), Some(shifted)) = (event.key, typed)
        && shifted != base
    {
        code.push_str(&format!(":{}", u32::from(shifted)));
    }
    let text = if has(REPORT_TEXT) && report_all && kind != KeyKind::Release && typed.is_some() {
        event.text.chars().map(|c| u32::from(c).to_string()).collect::<Vec<_>>().join(":")
    } else {
        String::new()
    };
    match (mods.is_empty(), text.is_empty()) {
        (true, true) => format!("\x1b[{code}{last}"),
        (false, true) => format!("\x1b[{code};{mods}{last}"),
        (_, false) => format!("\x1b[{code};{mods};{text}{last}"),
    }
    .into_bytes()
}

fn numbered(number: u32, mods: &str, last: char) -> Vec<u8> {
    let separator = if mods.is_empty() { "" } else { ";" };
    format!("\x1b[{number}{separator}{mods}{last}").into_bytes()
}

/// The number of a key in the kitty protocol. Keys without a character have
/// one from Unicode's private use area.
fn key_code(key: Key) -> u32 {
    match key {
        Key::Char(c) => c.into(),
        Key::Enter => 13,
        Key::Tab => 9,
        Key::Backspace => 127,
        Key::Escape => 27,
        Key::CapsLock => 57358,
        Key::ScrollLock => 57359,
        Key::NumLock => 57360,
        Key::PrintScreen => 57361,
        Key::Pause => 57362,
        Key::Menu => 57363,
        Key::F(n) => 57376 + u32::from(n).saturating_sub(13),
        Key::Shift => 57441,
        Key::Control => 57442,
        Key::Alt => 57443,
        Key::Super => 57444,
        // The rest have a `Form` and never get here.
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(key: Key, mods: Mods, text: &str, kind: KeyKind, modes: KeyModes) -> String {
        let event = KeyEvent { key, mods, kind, text: text.to_owned() };
        String::from_utf8(encode_key(&event, modes)).expect("UTF-8")
    }

    fn old(key: Key, mods: Mods, text: &str) -> String {
        send(key, mods, text, KeyKind::Press, KeyModes::default())
    }

    fn new(flags: u8, key: Key, mods: Mods, text: &str) -> String {
        send(key, mods, text, KeyKind::Press, KeyModes { kitty: flags, ..KeyModes::default() })
    }

    #[test]
    fn legacy_text_and_alt() {
        assert_eq!(old(Key::Char('a'), Mods::NONE, "a"), "a");
        assert_eq!(old(Key::Char('ß'), Mods::NONE, "ß"), "ß");
        assert_eq!(old(Key::Char('a'), Mods::ALT, "a"), "\x1ba");
    }

    #[test]
    fn legacy_control() {
        assert_eq!(old(Key::Char('c'), Mods::CTRL, "\x03"), "\x03");
        assert_eq!(old(Key::Char('c'), Mods::CTRL, "c"), "\x03");
        assert_eq!(old(Key::Char(' '), Mods::CTRL, " "), "\0");
        assert_eq!(old(Key::Char('8'), Mods::CTRL, "["), "\x1b");
        assert_eq!(old(Key::Char('x'), Mods::CTRL.with(Mods::ALT, true), "x"), "\x1b\x18");
    }

    #[test]
    fn legacy_named_keys() {
        assert_eq!(old(Key::Enter, Mods::NONE, "\r"), "\r");
        assert_eq!(old(Key::Tab, Mods::SHIFT, ""), "\x1b[Z");
        assert_eq!(old(Key::Backspace, Mods::NONE, ""), "\x7f");
        assert_eq!(old(Key::Backspace, Mods::CTRL, ""), "\x08");
        assert_eq!(old(Key::Up, Mods::NONE, ""), "\x1b[A");
        assert_eq!(old(Key::Left, Mods::CTRL, ""), "\x1b[1;5D");
        assert_eq!(old(Key::Delete, Mods::NONE, ""), "\x1b[3~");
        assert_eq!(old(Key::PageUp, Mods::SHIFT, ""), "\x1b[5;2~");
        assert_eq!(old(Key::Shift, Mods::SHIFT, ""), "");
    }

    #[test]
    fn legacy_function_keys() {
        let numbers = [15, 17, 18, 19, 20, 21, 23, 24];
        for (key, letter) in (1..=4).zip("PQRS".chars()) {
            assert_eq!(old(Key::F(key), Mods::NONE, ""), format!("\x1bO{letter}"));
        }
        for (key, number) in (5..=12).zip(numbers) {
            assert_eq!(old(Key::F(key), Mods::NONE, ""), format!("\x1b[{number}~"));
        }
    }

    #[test]
    fn legacy_modes() {
        let modes = KeyModes { app_cursor: true, newline: true, kitty: 0 };
        assert_eq!(send(Key::Up, Mods::NONE, "", KeyKind::Press, modes), "\x1bOA");
        assert_eq!(send(Key::Up, Mods::SHIFT, "", KeyKind::Press, modes), "\x1b[1;2A");
        assert_eq!(send(Key::Enter, Mods::NONE, "\r", KeyKind::Press, modes), "\r\n");
        assert_eq!(send(Key::Char('a'), Mods::NONE, "a", KeyKind::Release, modes), "");
    }

    #[test]
    fn kitty_disambiguates() {
        assert_eq!(new(1, Key::Char('a'), Mods::NONE, "a"), "a");
        assert_eq!(new(1, Key::Char('a'), Mods::SHIFT, "A"), "A");
        assert_eq!(new(1, Key::Char('i'), Mods::CTRL, "\t"), "\x1b[105;5u");
        assert_eq!(new(1, Key::Char('a'), Mods::ALT, "a"), "\x1b[97;3u");
        assert_eq!(new(1, Key::Escape, Mods::NONE, "\x1b"), "\x1b[27u");
        assert_eq!(new(1, Key::Enter, Mods::NONE, "\r"), "\r");
        assert_eq!(new(1, Key::Enter, Mods::SHIFT, "\r"), "\x1b[13;2u");
        assert_eq!(new(1, Key::Tab, Mods::CTRL, ""), "\x1b[9;5u");
        assert_eq!(new(1, Key::Shift, Mods::NONE, ""), "");
    }

    #[test]
    fn kitty_function_keys() {
        assert_eq!(new(1, Key::Up, Mods::NONE, ""), "\x1b[A");
        assert_eq!(new(1, Key::Up, Mods::CTRL, ""), "\x1b[1;5A");
        assert_eq!(new(1, Key::F(1), Mods::NONE, ""), "\x1b[P");
        assert_eq!(new(1, Key::F(3), Mods::NONE, ""), "\x1b[13~");
        assert_eq!(new(1, Key::F(5), Mods::SHIFT, ""), "\x1b[15;2~");
        assert_eq!(new(1, Key::F(13), Mods::NONE, ""), "\x1b[57376u");
        assert_eq!(new(1, Key::Menu, Mods::NONE, ""), "\x1b[57363u");
    }

    #[test]
    fn kitty_events() {
        let modes = KeyModes { kitty: 3, ..KeyModes::default() };
        assert_eq!(send(Key::Up, Mods::NONE, "", KeyKind::Repeat, modes), "\x1b[1;1:2A");
        assert_eq!(send(Key::Up, Mods::NONE, "", KeyKind::Release, modes), "\x1b[1;1:3A");
        assert_eq!(send(Key::Delete, Mods::CTRL, "", KeyKind::Release, modes), "\x1b[3;5:3~");
        assert_eq!(send(Key::Char('a'), Mods::NONE, "a", KeyKind::Release, modes), "");
        assert_eq!(send(Key::Enter, Mods::NONE, "\r", KeyKind::Release, modes), "");
        let without_events = KeyModes { kitty: 1, ..KeyModes::default() };
        assert_eq!(send(Key::Up, Mods::NONE, "", KeyKind::Release, without_events), "");
    }

    #[test]
    fn kitty_reports_everything_on_request() {
        assert_eq!(new(8, Key::Char('a'), Mods::NONE, "a"), "\x1b[97u");
        assert_eq!(new(8, Key::Enter, Mods::NONE, "\r"), "\x1b[13u");
        assert_eq!(new(8, Key::Shift, Mods::SHIFT, ""), "\x1b[57441;2u");
        assert_eq!(new(12, Key::Char('a'), Mods::SHIFT, "A"), "\x1b[97:65;2u");
        assert_eq!(new(24, Key::Char('a'), Mods::NONE, "a"), "\x1b[97;;97u");
        assert_eq!(new(28, Key::Char('a'), Mods::SHIFT, "A"), "\x1b[97:65;2;65u");
        assert_eq!(new(24, Key::Enter, Mods::NONE, "\r"), "\x1b[13u");
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Translates Qt's key events into the ones of `extilon-core`.

use extilon_core::input::{Key, KeyEvent, KeyKind, Mods};

const SHIFT: i32 = 0x0200_0000;
const CTRL: i32 = 0x0400_0000;
const ALT: i32 = 0x0800_0000;
const META: i32 = 0x1000_0000;

/// Translates `Qt::KeyboardModifiers`.
pub(crate) fn mods(qt: i32) -> Mods {
    Mods::NONE
        .with(Mods::SHIFT, qt & SHIFT != 0)
        .with(Mods::CTRL, qt & CTRL != 0)
        .with(Mods::ALT, qt & ALT != 0)
        .with(Mods::SUPER, qt & META != 0)
}

/// Translates a `QKeyEvent`, or returns `None` for keys no program asks for.
pub(crate) fn event(qt_key: i32, qt_mods: i32, text: String, kind: KeyKind) -> Option<KeyEvent> {
    let mut mods = mods(qt_mods);
    let key = key(qt_key, &text)?;
    // Qt counts a modifier as held by its own press but not by its release.
    // The kitty protocol wants the state that results from the event.
    let own = match key {
        Key::Shift => Mods::SHIFT,
        Key::Control => Mods::CTRL,
        Key::Alt => Mods::ALT,
        Key::Super => Mods::SUPER,
        _ => Mods::NONE,
    };
    mods = mods.with(own, kind != KeyKind::Release);
    Some(KeyEvent { key, mods, kind, text })
}

/// Named keys have the numbers of `Qt::Key`.
fn key(qt_key: i32, text: &str) -> Option<Key> {
    Some(match qt_key {
        0x0100_0000 => Key::Escape,
        // Shift+Tab has a name of its own in Qt.
        0x0100_0001 | 0x0100_0002 => Key::Tab,
        0x0100_0003 => Key::Backspace,
        // The second one is on the keypad.
        0x0100_0004 | 0x0100_0005 => Key::Enter,
        0x0100_0006 => Key::Insert,
        0x0100_0007 => Key::Delete,
        0x0100_0008 => Key::Pause,
        0x0100_0009 => Key::PrintScreen,
        0x0100_0010 => Key::Home,
        0x0100_0011 => Key::End,
        0x0100_0012 => Key::Left,
        0x0100_0013 => Key::Up,
        0x0100_0014 => Key::Right,
        0x0100_0015 => Key::Down,
        0x0100_0016 => Key::PageUp,
        0x0100_0017 => Key::PageDown,
        0x0100_0020 => Key::Shift,
        0x0100_0021 => Key::Control,
        0x0100_0022 => Key::Super,
        0x0100_0023 => Key::Alt,
        0x0100_0024 => Key::CapsLock,
        0x0100_0025 => Key::NumLock,
        0x0100_0026 => Key::ScrollLock,
        0x0100_0030..=0x0100_0052 => Key::F((qt_key - 0x0100_0030 + 1) as u8),
        0x0100_0055 => Key::Menu,
        // Other keys have the number of their character, in upper case.
        0x20..0x0100_0000 => {
            let ch = char::from_u32(qt_key as u32)?;
            Key::Char(ch.to_lowercase().next().unwrap_or(ch))
        }
        // Dead keys and the like, which matter only if they gave some text.
        _ => Key::Char(text.chars().next()?),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(qt_key: i32, qt_mods: i32, text: &str) -> Option<KeyEvent> {
        event(qt_key, qt_mods, text.to_owned(), KeyKind::Press)
    }

    #[test]
    fn letters_and_named_keys() {
        let ctrl_c = press(0x43, CTRL, "\x03").expect("a key");
        assert_eq!((ctrl_c.key, ctrl_c.mods), (Key::Char('c'), Mods::CTRL));
        assert_eq!(press(0x0100_0002, SHIFT, "").map(|e| e.key), Some(Key::Tab));
        assert_eq!(press(0x0100_003b, 0, "").map(|e| e.key), Some(Key::F(12)));
    }

    #[test]
    fn keys_without_meaning_are_dropped_unless_they_have_text() {
        assert_eq!(press(0x0100_1103, 0, ""), None);
        assert_eq!(press(0x01ff_ffff, 0, "é").map(|e| e.key), Some(Key::Char('é')));
    }

    #[test]
    fn a_modifier_counts_itself_only_while_it_is_down() {
        assert_eq!(press(0x0100_0020, 0, "").map(|e| e.mods), Some(Mods::SHIFT));
        let release = event(0x0100_0020, 0, String::new(), KeyKind::Release);
        assert_eq!(release.map(|e| e.mods), Some(Mods::NONE));
    }
}

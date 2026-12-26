// SPDX-License-Identifier: GPL-3.0-or-later
//! Character sets from before Unicode.
//!
//! A terminal has four slots, G0 to G3. `ESC ( 0` and its relatives load a set
//! into a slot, and control characters such as SO and SI choose the slot that
//! text is read through. Line-drawing programs still use this today.

use serde::{Deserialize, Serialize};

/// A character set that can be loaded into a slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Charset {
    #[default]
    Ascii,
    /// DEC Special Graphics, which has the box-drawing characters.
    LineDrawing,
    /// British, which has a pound sign in place of the number sign.
    British,
}

/// What `_` to `~` turn into in the line-drawing set.
const LINE_DRAWING: [char; 32] = [
    '\u{a0}', '◆', '▒', '␉', '␌', '␍', '␊', '°', '±', '␤', '␋', '┘', '┐', '┌', '└', '┼', '⎺', '⎻',
    '─', '⎼', '⎽', '├', '┤', '┴', '┬', '│', '≤', '≥', 'π', '≠', '£', '·',
];

/// The four slots and the one in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) struct Charsets {
    slots: [Charset; 4],
    active: usize,
    /// Slot for just the next character, chosen by SS2 or SS3.
    single_shift: Option<usize>,
}

impl Charsets {
    /// Loads the set named by the final byte of the sequence into a slot.
    pub(super) fn load(&mut self, slot: usize, name: u8) {
        self.slots[slot] = match name {
            b'0' | b'2' => Charset::LineDrawing,
            b'A' => Charset::British,
            _ => Charset::Ascii,
        };
    }

    /// Reads text through `slot` from now on.
    pub(super) fn activate(&mut self, slot: usize) {
        self.active = slot;
    }

    /// Reads only the next character through `slot`.
    pub(super) fn shift_once(&mut self, slot: usize) {
        self.single_shift = Some(slot);
    }

    /// Whether text passes through unchanged, which is nearly always.
    pub(super) fn is_plain(&self) -> bool {
        self.single_shift.is_none() && self.slots[self.active] == Charset::Ascii
    }

    /// Translates one character.
    pub(super) fn map(&mut self, ch: char) -> char {
        let slot = self.single_shift.take().unwrap_or(self.active);
        match (self.slots[slot], ch) {
            (Charset::LineDrawing, '_'..='~') => LINE_DRAWING[ch as usize - '_' as usize],
            (Charset::British, '#') => '£',
            _ => ch,
        }
    }
}

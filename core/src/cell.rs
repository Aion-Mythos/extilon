// SPDX-License-Identifier: GPL-3.0-or-later
//! One character cell and its attributes.

use serde::{Deserialize, Serialize};

use crate::color::Color;

/// Text attributes and cell markers, packed into 16 bits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Flags(u16);

impl Flags {
    /// Bold text.
    pub const BOLD: Self = Self(1);
    /// Dimmed text.
    pub const DIM: Self = Self(1 << 1);
    /// Italic text.
    pub const ITALIC: Self = Self(1 << 2);
    /// Blinking text.
    pub const BLINK: Self = Self(1 << 3);
    /// Foreground and background swapped.
    pub const INVERSE: Self = Self(1 << 4);
    /// Invisible text.
    pub const HIDDEN: Self = Self(1 << 5);
    /// Line through the text.
    pub const STRIKE: Self = Self(1 << 6);
    /// Line above the text.
    pub const OVERLINE: Self = Self(1 << 7);
    /// Left half of a character that is two cells wide.
    pub const WIDE: Self = Self(1 << 8);
    /// Right half of a wide character. It holds no text of its own.
    pub const WIDE_SPACER: Self = Self(1 << 9);
    /// Left empty at the end of a row because a wide character did not fit.
    /// Reflow removes these again.
    pub const WRAP_SPACER: Self = Self(1 << 10);

    const UNDERLINE_SHIFT: u16 = 12;
    const UNDERLINE_MASK: u16 = 0b111 << Self::UNDERLINE_SHIFT;
    const MARKERS: u16 = Self::WIDE.0 | Self::WIDE_SPACER.0 | Self::WRAP_SPACER.0;

    /// Whether every flag in `other` is set.
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Adds the flags in `other`.
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Removes the flags in `other`.
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    /// The kind of underline.
    pub const fn underline(self) -> Underline {
        match (self.0 & Self::UNDERLINE_MASK) >> Self::UNDERLINE_SHIFT {
            1 => Underline::Single,
            2 => Underline::Double,
            3 => Underline::Curly,
            4 => Underline::Dotted,
            5 => Underline::Dashed,
            _ => Underline::None,
        }
    }

    /// Changes the kind of underline.
    pub fn set_underline(&mut self, underline: Underline) {
        self.0 = self.0 & !Self::UNDERLINE_MASK | (underline as u16) << Self::UNDERLINE_SHIFT;
    }

    /// Only the text attributes, without the wide-character markers.
    pub const fn attributes(self) -> Self {
        Self(self.0 & !Self::MARKERS)
    }
}

impl std::ops::BitOr for Flags {
    type Output = Self;
    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// Kinds of underline. The numbers are the ones used in `CSI 4:n m`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Underline {
    /// No underline.
    #[default]
    None = 0,
    /// One straight line.
    Single = 1,
    /// Two straight lines.
    Double = 2,
    /// A wave, used by editors for errors.
    Curly = 3,
    /// Dots.
    Dotted = 4,
    /// Dashes.
    Dashed = 5,
}

/// What a click on a cell does. Only the built-in fetch creates `Copy` and
/// `OpenDirectory`. Programs in the terminal can create only `Link`, with
/// OSC 8, and a link opens only on Ctrl+click, so that a program cannot make a
/// plain click do something.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// Copy this text to the clipboard.
    Copy(String),
    /// Open this directory in the file manager.
    OpenDirectory(String),
    /// Open this address, which a program gave with OSC 8.
    Link(String),
}

/// One tile of an image: the part that covers a single cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ImageTile {
    /// Column of the tile within the image.
    pub col: u16,
    /// Row of the tile within the image.
    pub row: u16,
}

/// Rarely needed cell data. It lives on the heap so that plain cells stay
/// small.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Extra {
    /// Accents and other marks drawn on top of the character.
    pub combining: String,
    /// Underline colour, if it differs from the text colour.
    pub underline_color: Color,
    /// Part of the fetch logo to draw instead of text.
    pub image: Option<ImageTile>,
    /// What a click does.
    pub action: Option<std::sync::Arc<Action>>,
    /// Part of a picture from a program to draw instead of text.
    pub picture: Option<crate::image::PictureTile>,
}

/// One character cell.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cell {
    /// The character, or a space when the cell is empty.
    pub ch: char,
    /// Text colour.
    pub fg: Color,
    /// Background colour.
    pub bg: Color,
    /// Attributes and markers.
    pub flags: Flags,
    /// Data that few cells need.
    pub extra: Option<Box<Extra>>,
}

// Scrollback holds millions of cells, so growing one should be a decision.
const _: () = assert!(size_of::<Cell>() == 24);

impl Default for Cell {
    fn default() -> Self {
        Self::blank(Color::Default)
    }
}

impl Clone for Cell {
    fn clone(&self) -> Self {
        Self { extra: self.extra.clone(), ..*self }
    }

    /// Skips the heap work in the usual case where neither cell has extras.
    #[inline]
    fn clone_from(&mut self, source: &Self) {
        (self.ch, self.fg, self.bg, self.flags) = (source.ch, source.fg, source.bg, source.flags);
        if self.extra.is_some() || source.extra.is_some() {
            self.extra.clone_from(&source.extra);
        }
    }
}

impl Cell {
    /// An empty cell. Erasing keeps the current background colour, which is
    /// how programs paint large areas cheaply.
    pub const fn blank(bg: Color) -> Self {
        Self { ch: ' ', fg: Color::Default, bg, flags: Flags(0), extra: None }
    }

    /// Whether the cell looks the same as one that was never written to.
    pub fn is_blank(&self) -> bool {
        self.ch == ' '
            && self.bg == Color::Default
            && self.flags == Flags(0)
            && self.extra.is_none()
    }

    /// The rare data, created on first use.
    pub fn extra_mut(&mut self) -> &mut Extra {
        self.extra.get_or_insert_default()
    }

    /// Appends the cell's text, with its combining marks, to `out`.
    pub fn push_text(&self, out: &mut String) {
        if self.flags.contains(Flags::WIDE_SPACER) || self.flags.contains(Flags::WRAP_SPACER) {
            return;
        }
        out.push(self.ch);
        if let Some(extra) = &self.extra {
            out.push_str(&extra.combining);
        }
    }
}

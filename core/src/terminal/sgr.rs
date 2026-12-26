// SPDX-License-Identifier: GPL-3.0-or-later
//! SGR, "select graphic rendition": `CSI ... m` sets colours and attributes.

use std::fmt::Write;

use crate::cell::{Cell, Flags, Underline};
use crate::color::{Color, Rgb};
use crate::parser::Params;

/// Applies an SGR sequence to the pen, the cell that new text is copied from.
pub(super) fn apply(pen: &mut Cell, params: &Params) {
    if params.is_empty() {
        reset(pen);
        return;
    }
    let mut groups = params.groups();
    while let Some(group) = groups.next() {
        match group[0] {
            0 => reset(pen),
            1 => pen.flags.insert(Flags::BOLD),
            2 => pen.flags.insert(Flags::DIM),
            3 => pen.flags.insert(Flags::ITALIC),
            4 => pen.flags.set_underline(underline(group.get(1).copied())),
            5 | 6 => pen.flags.insert(Flags::BLINK),
            7 => pen.flags.insert(Flags::INVERSE),
            8 => pen.flags.insert(Flags::HIDDEN),
            9 => pen.flags.insert(Flags::STRIKE),
            21 => pen.flags.set_underline(Underline::Double),
            22 => pen.flags.remove(Flags::BOLD | Flags::DIM),
            23 => pen.flags.remove(Flags::ITALIC),
            24 => pen.flags.set_underline(Underline::None),
            25 => pen.flags.remove(Flags::BLINK),
            27 => pen.flags.remove(Flags::INVERSE),
            28 => pen.flags.remove(Flags::HIDDEN),
            29 => pen.flags.remove(Flags::STRIKE),
            n @ 30..=37 => pen.fg = Color::Indexed((n - 30) as u8),
            38 => pen.fg = extended(group, &mut groups).unwrap_or(pen.fg),
            39 => pen.fg = Color::Default,
            n @ 40..=47 => pen.bg = Color::Indexed((n - 40) as u8),
            48 => pen.bg = extended(group, &mut groups).unwrap_or(pen.bg),
            49 => pen.bg = Color::Default,
            53 => pen.flags.insert(Flags::OVERLINE),
            55 => pen.flags.remove(Flags::OVERLINE),
            58 => {
                if let Some(color) = extended(group, &mut groups) {
                    pen.extra_mut().underline_color = color;
                }
            }
            59 => pen.extra = None,
            n @ 90..=97 => pen.fg = Color::Indexed((n - 90 + 8) as u8),
            n @ 100..=107 => pen.bg = Color::Indexed((n - 100 + 8) as u8),
            _ => {}
        }
    }
}

/// `CSI 0 m` resets the style, but text stays part of an OSC 8 link until the
/// link itself is ended.
fn reset(pen: &mut Cell) {
    let link = pen.extra.as_mut().and_then(|extra| extra.action.take());
    *pen = Cell::default();
    if link.is_some() {
        pen.extra_mut().action = link;
    }
}

fn underline(style: Option<u16>) -> Underline {
    match style {
        Some(0) => Underline::None,
        Some(2) => Underline::Double,
        Some(3) => Underline::Curly,
        Some(4) => Underline::Dotted,
        Some(5) => Underline::Dashed,
        _ => Underline::Single,
    }
}

/// Reads the colour after 38, 48 or 58. Two spellings are in use:
///
/// - `38:2::r:g:b` and `38:5:n`, the standard form, in one group. Many
///   programs leave out the empty colour-space field: `38:2:r:g:b`.
/// - `38;2;r;g;b` and `38;5;n`, the common form, spread over groups.
fn extended<'a>(group: &[u16], rest: &mut impl Iterator<Item = &'a [u16]>) -> Option<Color> {
    let mut next = || rest.next().map(|group| group[0]);
    let (kind, values) = match group {
        [_, 2, _, r, g, b, ..] | [_, 2, r, g, b] => (2, [*r, *g, *b]),
        [_, 5, index, ..] => (5, [*index, 0, 0]),
        [_] => match next()? {
            2 => (2, [next()?, next()?, next()?]),
            5 => (5, [next()?, 0, 0]),
            _ => return None,
        },
        _ => return None,
    };
    let [a, b, c] = values.map(|v| u8::try_from(v).ok());
    Some(if kind == 2 { Color::Rgb(Rgb::new(a?, b?, c?)) } else { Color::Indexed(a?) })
}

/// Writes the pen back as SGR parameters, for programs that query it.
pub(super) fn describe(pen: &Cell) -> String {
    let mut out = String::from("0");
    let flags = [
        (Flags::BOLD, 1),
        (Flags::DIM, 2),
        (Flags::ITALIC, 3),
        (Flags::BLINK, 5),
        (Flags::INVERSE, 7),
        (Flags::HIDDEN, 8),
        (Flags::STRIKE, 9),
        (Flags::OVERLINE, 53),
    ];
    for (flag, code) in flags {
        if pen.flags.contains(flag) {
            let _ = write!(out, ";{code}");
        }
    }
    if pen.flags.underline() != Underline::None {
        let _ = write!(out, ";4:{}", pen.flags.underline() as u8);
    }
    let underline_color = pen.extra.as_ref().map_or(Color::Default, |e| e.underline_color);
    for (code, color) in [(38, pen.fg), (48, pen.bg), (58, underline_color)] {
        // Writing to a String cannot fail.
        let _ = match color {
            Color::Default => Ok(()),
            Color::Indexed(index) => write!(out, ";{code}:5:{index}"),
            Color::Rgb(Rgb { r, g, b }) => write!(out, ";{code}:2::{r}:{g}:{b}"),
        };
    }
    out
}

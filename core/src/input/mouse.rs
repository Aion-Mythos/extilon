// SPDX-License-Identifier: GPL-3.0-or-later
//! Encodes mouse events for programs that asked for them.

use super::Mods;
use crate::terminal::{Modes, MouseMode};

/// A mouse button, or a step of the wheel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the names are the documentation")]
pub enum MouseButton {
    Left = 0,
    Middle = 1,
    Right = 2,
    /// No button, for plain movement.
    None = 3,
    WheelUp = 64,
    WheelDown = 65,
    WheelLeft = 66,
    WheelRight = 67,
}

/// What the mouse did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs, reason = "the names are the documentation")]
pub enum MouseKind {
    Press,
    Release,
    Move,
}

/// One mouse event, at a cell counted from 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MouseEvent {
    /// What happened.
    pub kind: MouseKind,
    /// The button, or for movement the one that is held.
    pub button: MouseButton,
    /// The modifiers held.
    pub mods: Mods,
    /// Row under the mouse.
    pub row: usize,
    /// Column under the mouse.
    pub col: usize,
}

/// Encodes a mouse event, or returns nothing if the program does not want it.
pub fn encode_mouse(event: MouseEvent, modes: &Modes) -> Vec<u8> {
    let wanted = match event.kind {
        MouseKind::Press => modes.mouse >= MouseMode::Press,
        MouseKind::Release => modes.mouse >= MouseMode::Click,
        MouseKind::Move if event.button == MouseButton::None => modes.mouse == MouseMode::Motion,
        MouseKind::Move => modes.mouse >= MouseMode::Drag,
    };
    if !wanted {
        return Vec::new();
    }
    let mut code = event.button as u8;
    if event.kind == MouseKind::Move {
        code += 32;
    }
    for (modifier, bit) in [(Mods::SHIFT, 4), (Mods::ALT, 8), (Mods::CTRL, 16)] {
        if event.mods.contains(modifier) && modes.mouse != MouseMode::Press {
            code += bit;
        }
    }
    let (col, row) = (event.col + 1, event.row + 1);
    if modes.mouse_sgr {
        let last = if event.kind == MouseKind::Release { 'm' } else { 'M' };
        return format!("\x1b[<{code};{col};{row}{last}").into_bytes();
    }
    // The old format has one byte per number, and cannot say which button went
    // up. Positions beyond 223 do not fit and are not sent.
    if event.kind == MouseKind::Release {
        code = code & !3 | 3;
    }
    match (u8::try_from(col + 32), u8::try_from(row + 32)) {
        (Ok(col), Ok(row)) => vec![0x1b, b'[', b'M', code + 32, col, row],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(mouse: MouseMode, sgr: bool, kind: MouseKind, button: MouseButton) -> Vec<u8> {
        let modes = Modes { mouse, mouse_sgr: sgr, ..Modes::default() };
        let event = MouseEvent { kind, button, mods: Mods::NONE, row: 4, col: 9 };
        encode_mouse(event, &modes)
    }

    #[test]
    fn sgr_reports() {
        use {MouseButton as B, MouseKind as K, MouseMode as M};
        assert_eq!(send(M::Click, true, K::Press, B::Left), b"\x1b[<0;10;5M");
        assert_eq!(send(M::Click, true, K::Release, B::Right), b"\x1b[<2;10;5m");
        assert_eq!(send(M::Click, true, K::Press, B::WheelDown), b"\x1b[<65;10;5M");
        assert_eq!(send(M::Drag, true, K::Move, B::Left), b"\x1b[<32;10;5M");
        assert_eq!(send(M::Motion, true, K::Move, B::None), b"\x1b[<35;10;5M");
    }

    #[test]
    fn only_wanted_events_are_sent() {
        use {MouseButton as B, MouseKind as K, MouseMode as M};
        assert_eq!(send(M::Off, true, K::Press, B::Left), b"");
        assert_eq!(send(M::Press, true, K::Release, B::Left), b"");
        assert_eq!(send(M::Click, true, K::Move, B::Left), b"");
        assert_eq!(send(M::Drag, true, K::Move, B::None), b"");
    }

    #[test]
    fn old_reports() {
        use {MouseButton as B, MouseKind as K, MouseMode as M};
        assert_eq!(send(M::Click, false, K::Press, B::Left), b"\x1b[M \x2a\x25");
        assert_eq!(send(M::Click, false, K::Release, B::Left), b"\x1b[M#\x2a\x25");
        let modes = Modes { mouse: M::Click, ..Modes::default() };
        let far =
            MouseEvent { kind: K::Press, button: B::Left, mods: Mods::NONE, row: 0, col: 300 };
        assert_eq!(encode_mouse(far, &modes), b"");
    }

    #[test]
    fn modifiers_are_added() {
        let modes = Modes { mouse: MouseMode::Click, mouse_sgr: true, ..Modes::default() };
        let mods = Mods::CTRL.with(Mods::SHIFT, true);
        let event =
            MouseEvent { kind: MouseKind::Press, button: MouseButton::Left, mods, row: 0, col: 0 };
        assert_eq!(encode_mouse(event, &modes), b"\x1b[<20;1;1M");
    }
}

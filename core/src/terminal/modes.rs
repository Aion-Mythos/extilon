// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings that programs switch on and off with `CSI h` and `CSI l`.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use super::{CursorStyle, Terminal};

/// Which mouse events the program wants to hear about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Default, Serialize, Deserialize)]
pub enum MouseMode {
    /// None. The mouse selects text.
    #[default]
    Off,
    /// Presses only, the oldest form.
    Press,
    /// Presses and releases.
    Click,
    /// Also movement while a button is held.
    Drag,
    /// All movement.
    Motion,
}

/// Every on/off setting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Modes {
    /// Arrow keys send `ESC O A` instead of `ESC [ A`.
    pub app_cursor: bool,
    /// Text wraps at the right edge.
    pub autowrap: bool,
    /// Row 1 is the top of the scroll region.
    pub origin: bool,
    /// New text pushes existing text to the right.
    pub insert: bool,
    /// Line feed also returns to column 1, and Enter sends CR LF.
    pub newline: bool,
    /// The cursor is shown.
    pub cursor_visible: bool,
    /// Foreground and background are swapped on the whole screen.
    pub reverse_video: bool,
    /// Pastes are wrapped in markers.
    pub bracketed_paste: bool,
    /// Focus changes are reported.
    pub focus: bool,
    /// Which mouse events are reported.
    pub mouse: MouseMode,
    /// Mouse reports use the SGR format, which has no size limit.
    pub mouse_sgr: bool,
    /// The wheel sends arrow keys on the alternate screen.
    pub alternate_scroll: bool,
    /// Mode 3 (132 columns) is allowed to clear the screen.
    pub(crate) allow_columns: bool,
    /// Set while the program is in the middle of drawing a frame.
    #[serde(skip)]
    pub(crate) sync_since: Option<Instant>,
}

impl Default for Modes {
    fn default() -> Self {
        Self {
            app_cursor: false,
            autowrap: true,
            origin: false,
            insert: false,
            newline: false,
            cursor_visible: true,
            reverse_video: false,
            bracketed_paste: false,
            focus: false,
            mouse: MouseMode::Off,
            mouse_sgr: false,
            alternate_scroll: true,
            allow_columns: false,
            sync_since: None,
        }
    }
}

impl Terminal {
    /// `CSI h` and `CSI l`: the few ANSI modes.
    pub(super) fn set_ansi_mode(&mut self, mode: u16, on: bool) {
        match mode {
            4 => self.modes.insert = on,
            20 => self.modes.newline = on,
            _ => {}
        }
    }

    /// `CSI ? h` and `CSI ? l`: the DEC and xterm modes.
    pub(super) fn set_private_mode(&mut self, mode: u16, on: bool) {
        match mode {
            1 => self.modes.app_cursor = on,
            3 if self.modes.allow_columns => self.reset_columns(),
            5 => self.modes.reverse_video = on,
            6 => {
                self.modes.origin = on;
                self.move_to(0, 0);
            }
            7 => self.modes.autowrap = on,
            9 => self.set_mouse(MouseMode::Press, on),
            12 => self.cursor_style = Some(CursorStyle { blink: on, ..self.cursor_style() }),
            25 => self.modes.cursor_visible = on,
            40 => self.modes.allow_columns = on,
            47 | 1047 => self.switch_screen(on, false),
            1000 => self.set_mouse(MouseMode::Click, on),
            1002 => self.set_mouse(MouseMode::Drag, on),
            1003 => self.set_mouse(MouseMode::Motion, on),
            1004 => self.modes.focus = on,
            1006 => self.modes.mouse_sgr = on,
            1007 => self.modes.alternate_scroll = on,
            1048 if on => self.save_cursor(),
            1048 => self.restore_cursor(),
            1049 => self.switch_screen(on, true),
            2004 => self.modes.bracketed_paste = on,
            2026 => self.modes.sync_since = on.then(Instant::now),
            _ => {}
        }
    }

    fn set_mouse(&mut self, mode: MouseMode, on: bool) {
        self.modes.mouse = if on { mode } else { MouseMode::Off };
    }

    /// Answers `CSI ? mode $ p`: 1 is on, 2 is off, 0 is unknown.
    pub(super) fn report_private_mode(&mut self, mode: u16) {
        let modes = &self.modes;
        let state = match mode {
            1 => Some(modes.app_cursor),
            5 => Some(modes.reverse_video),
            6 => Some(modes.origin),
            7 => Some(modes.autowrap),
            9 => Some(modes.mouse == MouseMode::Press),
            12 => Some(self.cursor_style().blink),
            25 => Some(modes.cursor_visible),
            40 => Some(modes.allow_columns),
            47 | 1047 | 1049 => Some(self.is_alternate()),
            1000 => Some(modes.mouse == MouseMode::Click),
            1002 => Some(modes.mouse == MouseMode::Drag),
            1003 => Some(modes.mouse == MouseMode::Motion),
            1004 => Some(modes.focus),
            1006 => Some(modes.mouse_sgr),
            1007 => Some(modes.alternate_scroll),
            2004 => Some(modes.bracketed_paste),
            2026 => Some(modes.sync_since.is_some()),
            _ => None,
        };
        let code = state.map_or(0, |on| if on { 1 } else { 2 });
        self.reply(&format!("\x1b[?{mode};{code}$y"));
    }

    /// Answers `CSI mode $ p`.
    pub(super) fn report_ansi_mode(&mut self, mode: u16) {
        let code = match mode {
            4 => 2 - u8::from(self.modes.insert),
            20 => 2 - u8::from(self.modes.newline),
            _ => 0,
        };
        self.reply(&format!("\x1b[{mode};{code}$y"));
    }

    /// Switching between 80 and 132 columns. A window that the compositor
    /// tiles cannot choose its width, so only the side effects happen: the
    /// screen is cleared and the margins are reset.
    fn reset_columns(&mut self) {
        self.reset_margins();
        self.erase_rows(0, self.rows());
        self.move_to(0, 0);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! The configuration of Extilon.
//!
//! `init.lua` returns a table. [`Config::load`] runs it, lays over it what
//! the settings page of the window chose (see [`choices`]), checks every value
//! and gives back plain Rust structs, so that Lua stays inside this crate.
//! [`watch`] calls back when a file changes.
//!
//! A mistake never leaves half a configuration behind: loading either gives a
//! complete [`Config`] or a [`ConfigError`] of one line for the user to read.

pub mod choices;
mod files;
mod layout;
mod lua;
mod section;
mod theme;
mod watch;

use std::fmt;
use std::path::{Path, PathBuf};

use extilon_core::terminal::{CursorShape, CursorStyle};

pub use files::{directory, install_defaults};
pub use layout::load_layout;
pub use theme::Theme;
pub use watch::watch;

use section::Section;

/// What is wrong with the configuration, in one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(String);

impl ConfigError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }
}

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

/// All settings.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    /// The font of the grid.
    pub font: Font,
    /// The colours.
    pub theme: Theme,
    /// How the cursor looks until a program changes it.
    pub cursor: CursorStyle,
    /// Rows of history per pane.
    pub scrollback: usize,
    /// Space around the grid, in logical pixels.
    pub padding: f32,
    /// How much panes without the focus fade into the background, from 0 for
    /// not at all to 1.
    pub dim: f64,
    /// The system information in the first tab.
    pub fetch: Fetch,
    /// Programs that should not be closed by accident, such as `pacman`,
    /// `mkfs.*` or `git rebase`.
    pub guard: Vec<String>,
    /// Keyboard shortcuts, in the notation of Qt (`Ctrl+Shift+T`). An empty
    /// one is switched off.
    pub keys: Vec<(&'static str, String)>,
    /// The layouts that have a shortcut, each with its name for [`load_layout`]
    /// and the keys.
    pub layouts: Vec<(String, String)>,
}

/// The font of the grid.
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    /// Name of the family, as `fc-list` shows it.
    pub family: String,
    /// Size in points.
    pub size: f64,
}

/// Which tabs show the fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FetchShow {
    /// Only the first tab of a window.
    FirstTab,
    /// Every new tab.
    EveryTab,
    /// None, unless asked for with the shortcut or the menu.
    Never,
}

/// The logo beside the fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchLogo {
    /// The logo of Extilon.
    Builtin,
    /// The logo as text.
    Ascii,
    /// No logo.
    Hidden,
    /// A PNG or SVG file.
    File(PathBuf),
}

/// The system information in the first tab.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetch {
    /// Which tabs show it.
    pub show: FetchShow,
    /// The logo beside it.
    pub logo: FetchLogo,
    /// Modules that are switched off, by their names in [`FETCH_MODULES`].
    pub hidden: Vec<&'static str>,
    /// Whether `init.lua` adds lines of its own. See [`Config::custom_lines`].
    pub has_custom: bool,
}

/// Every module of the fetch, in the order they are shown.
pub const FETCH_MODULES: [&str; 13] = [
    "os", "kernel", "desktop", "uptime", "packages", "cpu", "gpu", "memory", "disk", "ip", "theme",
    "font", "renderer",
];

/// Every action that has a shortcut, with the default.
const KEYS: [(&str, &str); 22] = [
    ("new_tab", "Ctrl+Shift+T"),
    ("next_tab", "Ctrl+Tab"),
    ("previous_tab", "Ctrl+Shift+Tab"),
    ("split_right", "Ctrl+Shift+D"),
    ("split_down", "Ctrl+Shift+E"),
    ("focus_left", "Alt+Left"),
    ("focus_right", "Alt+Right"),
    ("focus_up", "Alt+Up"),
    ("focus_down", "Alt+Down"),
    ("resize_left", "Alt+Shift+Left"),
    ("resize_right", "Alt+Shift+Right"),
    ("resize_up", "Alt+Shift+Up"),
    ("resize_down", "Alt+Shift+Down"),
    ("zoom", "Ctrl+Shift+Z"),
    ("close_pane", "Ctrl+Shift+W"),
    ("detach", "Ctrl+Shift+Q"),
    ("copy", "Ctrl+Shift+C"),
    ("paste", "Ctrl+Shift+V"),
    ("page_up", "Shift+PgUp"),
    ("page_down", "Shift+PgDown"),
    ("fetch", "Ctrl+Shift+F"),
    ("settings", "Ctrl+,"),
];

const GUARD: [&str; 9] =
    ["pacman", "paru", "yay", "dd", "mkfs.*", "fdisk", "parted", "git rebase", "git merge"];

impl Default for Config {
    fn default() -> Self {
        Self {
            font: Font { family: "JetBrains Mono NL".into(), size: 11.0 },
            theme: Theme::default(),
            cursor: CursorStyle { shape: CursorShape::Block, blink: true },
            scrollback: 10_000,
            padding: 6.0,
            dim: 0.2,
            fetch: Fetch {
                show: FetchShow::FirstTab,
                logo: FetchLogo::Builtin,
                hidden: Vec::new(),
                has_custom: false,
            },
            guard: GUARD.map(String::from).to_vec(),
            keys: KEYS.map(|(name, keys)| (name, keys.to_owned())).to_vec(),
            layouts: Vec::new(),
        }
    }
}

impl Config {
    /// Loads `init.lua` and the theme it names from `dir`.
    ///
    /// Without an `init.lua` every setting has its default.
    ///
    /// # Errors
    ///
    /// Fails if a file cannot be read, if Lua reports an error, or if a
    /// setting is unknown or has a value that makes no sense.
    pub fn load(dir: &Path) -> Result<Self, ConfigError> {
        let init = files::read_optional(&dir.join("init.lua"))?;
        let settings = files::read_optional(&dir.join(choices::FILE))?;
        if init.is_none() && settings.is_none() {
            return Ok(Self::default());
        }
        let lua = lua::state(dir)?;
        let table = match &init {
            Some(source) => lua::run(&lua, "init.lua", source)?,
            None => lua.create_table().map_err(|error| ConfigError::new(error.to_string()))?,
        };
        // What the settings page chose comes last, so that it counts.
        if let Some(source) = &settings {
            let over = lua::run(&lua, choices::FILE, source)?;
            choices::lay_over(&table, &over)
                .map_err(|error| ConfigError::new(format!("{}: {error}", choices::FILE)))?;
        }
        let mut root = Section::new("", table);
        let default = Self::default();

        let mut config = Self {
            theme: match root.string("theme")? {
                Some(name) => Theme::load(dir, &name)?,
                None => default.theme,
            },
            scrollback: root
                .number("scrollback", 0.0..=1_000_000.0)?
                .map_or(default.scrollback, |rows| rows as usize),
            padding: root.number("padding", 0.0..=100.0)?.map_or(default.padding, |px| px as f32),
            guard: root.strings("guard")?.unwrap_or(default.guard),
            ..default
        };
        if let Some(mut font) = root.section("font")? {
            config.font.family = font.string("family")?.unwrap_or(config.font.family);
            config.font.size = font.number("size", 4.0..=96.0)?.unwrap_or(config.font.size);
            font.finish()?;
        }
        if let Some(mut cursor) = root.section("cursor")? {
            let shapes = [
                ("block", CursorShape::Block),
                ("underline", CursorShape::Underline),
                ("bar", CursorShape::Bar),
            ];
            config.cursor.shape = cursor.choice("shape", &shapes)?.unwrap_or(config.cursor.shape);
            config.cursor.blink = cursor.boolean("blink")?.unwrap_or(config.cursor.blink);
            cursor.finish()?;
        }
        if let Some(mut keys) = root.section("keys")? {
            for (name, shortcut) in &mut config.keys {
                // `false` reads better than an empty string for "no shortcut".
                *shortcut = keys.string_or_false(name)?.unwrap_or(std::mem::take(shortcut));
            }
            if let Some(layouts) = keys.section("layouts")? {
                config.layouts = layouts.texts()?;
            }
            keys.finish()?;
        }
        if let Some(mut panes) = root.section("panes")? {
            config.dim = panes.number("dim", 0.0..=1.0)?.unwrap_or(config.dim);
            panes.finish()?;
        }
        if let Some(fetch) = root.section("fetch")? {
            config.fetch.read(fetch, dir)?;
        }
        root.finish()?;
        Ok(config)
    }

    /// Runs the functions in `fetch.custom` and returns their lines as pairs
    /// of a label and a text.
    ///
    /// They run in a Lua state of their own, because they may take a while and
    /// are therefore called on another thread than the one that loaded the
    /// configuration. A function that fails gives a line with its error.
    #[must_use]
    pub fn custom_lines(dir: &Path) -> Vec<(String, String)> {
        let run = || -> Result<_, ConfigError> {
            let source = files::read_optional(&dir.join("init.lua"))?.unwrap_or_default();
            let lua = lua::state(dir)?;
            let mut root = Section::new("", lua::run(&lua, "init.lua", &source)?);
            let Some(mut fetch) = root.section("fetch")? else { return Ok(Vec::new()) };
            Ok(fetch.functions("custom")?.iter().map(lua::call_custom).collect())
        };
        run().unwrap_or_else(|error| vec![("Error".into(), error.to_string())])
    }
}

impl Fetch {
    fn read(&mut self, mut section: Section, dir: &Path) -> Result<(), ConfigError> {
        let shows = [
            ("first-tab", FetchShow::FirstTab),
            ("every-tab", FetchShow::EveryTab),
            ("never", FetchShow::Never),
        ];
        self.show = section.choice("show", &shows)?.unwrap_or(self.show);
        self.logo = match section.string_or_false("logo")?.as_deref() {
            None | Some("extilon") => FetchLogo::Builtin,
            Some("") => FetchLogo::Hidden,
            Some("ascii") => FetchLogo::Ascii,
            Some(path) => FetchLogo::File(files::expand(dir, path)),
        };
        self.has_custom = !section.functions("custom")?.is_empty();
        if let Some(mut modules) = section.section("modules")? {
            for name in FETCH_MODULES {
                if modules.boolean(name)? == Some(false) {
                    self.hidden.push(name);
                }
            }
            modules.finish()?;
        }
        section.finish()
    }
}

#[cfg(test)]
mod tests;

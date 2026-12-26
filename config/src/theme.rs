// SPDX-License-Identifier: GPL-3.0-or-later
//! Themes: Lua files that return a table of colours.

use std::path::Path;

use extilon_core::color::{Palette, Rgb};

use crate::section::Section;
use crate::{ConfigError, files, lua};

/// The colours of the terminal and of the window around it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Theme {
    /// The name used in `init.lua`, which is the file name without `.lua`.
    pub name: String,
    /// The colours of the grid.
    pub palette: Palette,
    /// Background of the tab bar, menus and panels.
    pub surface: Rgb,
    /// Lines between panes.
    pub border: Rgb,
    /// Text that matters less.
    pub muted: Rgb,
    /// Marks the current tab and things that can be clicked.
    pub accent: Rgb,
    /// Warnings, and the edge of a tab in which a program runs as root.
    pub warning: Rgb,
}

/// The themes that come with Extilon. Their files are only copies, so a
/// deleted file does not stop the terminal from starting.
pub(crate) const BUILTIN: [(&str, &str); 2] = [
    ("catppuccin-mocha", include_str!("../lua/themes/catppuccin-mocha.lua")),
    ("nord", include_str!("../lua/themes/nord.lua")),
];

impl Default for Theme {
    fn default() -> Self {
        let (name, source) = BUILTIN[0];
        Self::parse(Path::new(""), name, source).expect("a test loads every built-in theme")
    }
}

impl Theme {
    /// Loads `themes/NAME.lua`, or the built-in theme of that name.
    ///
    /// # Errors
    ///
    /// Fails if there is no such theme or it is wrong.
    pub fn load(dir: &Path, name: &str) -> Result<Self, ConfigError> {
        // A name, not a path: it must not lead out of the directory.
        if name.is_empty() || name.contains(['/', '\0']) {
            return Err(ConfigError::new(format!("\"{name}\" is not the name of a theme")));
        }
        let file = files::read_optional(&dir.join(format!("themes/{name}.lua")))?;
        let builtin = BUILTIN.iter().find(|(builtin, _)| *builtin == name);
        let source = file.as_deref().or(builtin.map(|(_, source)| *source));
        let missing = || ConfigError::new(format!("there is no theme themes/{name}.lua"));
        Self::parse(dir, name, source.ok_or_else(missing)?)
    }

    fn parse(dir: &Path, name: &str, source: &str) -> Result<Self, ConfigError> {
        let file = format!("themes/{name}.lua");
        let lua = lua::state(dir)?;
        let mut section = Section::new(&format!("{file}: "), lua::run(&lua, &file, source)?);

        let names = section.strings("ansi")?.unwrap_or_default();
        let ansi: Vec<Rgb> = names.iter().filter_map(|color| Rgb::parse(color)).collect();
        let ansi = <[Rgb; 16]>::try_from(ansi)
            .map_err(|_| ConfigError::new(format!("{file}: ansi must be a list of 16 colours")))?;
        let mut required = |name| {
            color(&mut section, name)?
                .ok_or_else(|| ConfigError::new(format!("{file}: {name} is missing")))
        };
        let (foreground, background) = (required("foreground")?, required("background")?);

        let mut palette = Palette::new(ansi, foreground, background);
        palette.cursor = color(&mut section, "cursor")?.unwrap_or(palette.cursor);
        palette.selection = color(&mut section, "selection")?.unwrap_or(palette.selection);
        let theme = Self {
            name: name.to_owned(),
            surface: color(&mut section, "surface")?.unwrap_or(background.mix(foreground, 0.08)),
            border: color(&mut section, "border")?.unwrap_or(background.mix(foreground, 0.2)),
            muted: color(&mut section, "muted")?.unwrap_or(background.mix(foreground, 0.6)),
            accent: color(&mut section, "accent")?.unwrap_or(ansi[4]),
            warning: color(&mut section, "warning")?.unwrap_or(ansi[1]),
            palette,
        };
        section.finish()?;
        Ok(theme)
    }
}

fn color(section: &mut Section, name: &'static str) -> Result<Option<Rgb>, ConfigError> {
    let Some(text) = section.string(name)? else { return Ok(None) };
    let wrong = || ConfigError::new(format!("{name}: \"{text}\" is not a colour like \"#89b4fa\""));
    Rgb::parse(&text).map(Some).ok_or_else(wrong)
}

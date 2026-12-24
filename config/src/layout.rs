// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the files in `layouts/`, each of which describes the panes of a tab.
//!
//! A table is either a pane, with a directory and a command that are both
//! optional, or a split with at least two tables inside:
//!
//! ```lua
//! return {
//!   split = "right", ratio = 0.6,
//!   { cwd = "~/shop", command = "nvim ." },
//!   { split = "down", { cwd = "~/shop", command = "npm run dev" }, {} },
//! }
//! ```

use std::path::Path;

use extilon_layout::{Axis, Layout};
use extilon_proto::Start;

use crate::section::Section;
use crate::{ConfigError, files, lua};

/// Loads the layout with a name from `dir`, the directory of the configuration.
///
/// # Errors
///
/// Fails if there is no such layout or if something in it is wrong, such as a
/// directory that does not exist.
pub fn load_layout(dir: &Path, name: &str) -> Result<Layout<Start>, ConfigError> {
    let file = format!("layouts/{name}.lua");
    let Some(source) = files::read_optional(&dir.join(&file))? else {
        let path = dir.join(&file);
        return Err(ConfigError::new(format!("there is no {}", path.display())));
    };
    let lua = lua::state(dir)?;
    let table = lua::run(&lua, &file, &source)?;
    read(Section::new("", table)).map_err(|error| ConfigError::new(format!("{file}: {error}")))
}

fn read(mut section: Section) -> Result<Layout<Start>, ConfigError> {
    let inside = section.items()?;
    if inside.is_empty() {
        let start = Start { cwd: directory(&mut section)?, command: section.string("command")? };
        section.finish()?;
        return Ok(Layout::Pane(start));
    }
    let axes = [("right", Axis::Right), ("down", Axis::Down)];
    let axis = section.choice("split", &axes)?.unwrap_or(Axis::Right);
    let ratio = section.number("ratio", 0.05..=0.95)?;
    match (inside.len(), ratio) {
        (1, _) => return Err(section.error("a split needs at least two panes")),
        (3.., Some(_)) => return Err(section.error("ratio only works with two panes")),
        _ => {}
    }
    section.finish()?;
    let mut panes = inside.into_iter().map(read).collect::<Result<Vec<_>, _>>()?;
    // From the last one back, so that each split has one pane and the rest.
    let mut layout = panes.pop().unwrap_or(Layout::Pane(Start::default()));
    for (after, pane) in (1_u16..).zip(panes.into_iter().rev()) {
        let share = ratio.map_or(1.0 / f32::from(after + 1), |ratio| ratio as f32);
        layout = Layout::split(axis, share, pane, layout);
    }
    Ok(layout)
}

fn directory(section: &mut Section) -> Result<Option<String>, ConfigError> {
    let Some(text) = section.string("cwd")? else { return Ok(None) };
    let text = if text == "~" { "~/" } else { &text };
    let path = files::expand(Path::new(""), text);
    match path.to_str() {
        Some(path) if Path::new(path).is_absolute() && Path::new(path).is_dir() => {
            Ok(Some(path.to_owned()))
        }
        _ => Err(section.error(&format!("cwd {text} is not a directory with a full path"))),
    }
}

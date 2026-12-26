// SPDX-License-Identifier: GPL-3.0-or-later
//! What the settings page of the window changes.
//!
//! The page writes `settings.lua` beside `init.lua`, and [`Config::load`] lays
//! it over `init.lua`. So `init.lua` stays as the user wrote it, with its
//! comments and functions, and a choice made on the page always counts. Taking
//! a line out of `settings.lua` lets `init.lua` decide again.
//!
//! [`Config::load`]: crate::Config::load

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

use mlua::{Table, Value};

use crate::{ConfigError, files, lua, theme};

/// The file that the settings page writes.
pub const FILE: &str = "settings.lua";

/// Every setting on the page, by its path in the table.
pub const KEYS: [&str; 10] = [
    "theme",
    "font.family",
    "font.size",
    "cursor.shape",
    "cursor.blink",
    "padding",
    "panes.dim",
    "scrollback",
    "fetch.show",
    "fetch.logo",
];

/// A value that the page can choose.
#[derive(Debug, Clone, PartialEq)]
pub enum Choice {
    /// A name, such as that of a theme.
    Text(String),
    /// A number, such as the size of the font.
    Number(f64),
    /// On or off. `fetch.logo` is off as `false`.
    Flag(bool),
}

/// The choices in `settings.lua`, by their paths in [`KEYS`]. Anything else
/// in the file is left out.
///
/// # Errors
///
/// Fails if the file cannot be read or is not Lua that returns a table.
pub fn load(dir: &Path) -> Result<BTreeMap<String, Choice>, ConfigError> {
    let Some(source) = files::read_optional(&dir.join(FILE))? else {
        return Ok(BTreeMap::new());
    };
    let lua = lua::state(dir)?;
    let table = lua::run(&lua, FILE, &source)?;
    let mut choices = BTreeMap::new();
    for key in KEYS {
        if let Some(choice) = find(&table, key) {
            choices.insert(key.to_owned(), choice);
        }
    }
    Ok(choices)
}

fn find(table: &Table, key: &str) -> Option<Choice> {
    let (head, rest) = key.split_once('.').map_or((key, None), |(head, rest)| (head, Some(rest)));
    let value: Value = table.get(head).ok()?;
    match (value, rest) {
        (Value::Table(inner), Some(rest)) => find(&inner, rest),
        (Value::String(text), None) => Some(Choice::Text(text.to_str().ok()?.to_owned())),
        (Value::Integer(number), None) => Some(Choice::Number(number as f64)),
        (Value::Number(number), None) => Some(Choice::Number(number)),
        (Value::Boolean(flag), None) => Some(Choice::Flag(flag)),
        _ => None,
    }
}

/// Sets one choice, or takes it out with `None`, and writes the file again.
/// Unknown keys are refused.
///
/// # Errors
///
/// Fails if the file cannot be read or written.
pub fn set(dir: &Path, key: &str, choice: Option<Choice>) -> Result<(), ConfigError> {
    if !KEYS.contains(&key) {
        return Err(ConfigError::new(format!("{key} cannot be set on the settings page")));
    }
    let mut choices = load(dir)?;
    match choice {
        Some(choice) => choices.insert(key.to_owned(), choice),
        None => choices.remove(key),
    };
    let path = dir.join(FILE);
    let failed = |error: std::io::Error| ConfigError::new(format!("cannot write {FILE}: {error}"));
    fs::create_dir_all(dir).map_err(failed)?;
    if choices.is_empty() {
        return match fs::remove_file(&path) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(failed(error)),
            _ => Ok(()),
        };
    }
    // Written beside it and moved, so that the watcher never reads half.
    let new = path.with_extension("lua.new");
    fs::write(&new, source(&choices)).map_err(failed)?;
    fs::rename(new, path).map_err(failed)
}

/// The file for some choices.
fn source(choices: &BTreeMap<String, Choice>) -> String {
    let mut groups: BTreeMap<&str, Vec<(&str, &Choice)>> = BTreeMap::new();
    let mut top = Vec::new();
    for key in KEYS {
        let Some(choice) = choices.get(key) else { continue };
        match key.split_once('.') {
            Some((group, name)) => groups.entry(group).or_default().push((name, choice)),
            None => top.push((key, choice)),
        }
    }
    let mut text = String::from(
        "-- Written by the settings page of Extilon. It comes after init.lua, so\n\
         -- what is here counts. Remove a line to let init.lua decide again.\n\
         return {\n",
    );
    for (key, choice) in top {
        let _ = writeln!(text, "  {key} = {},", lua_value(choice));
    }
    for (group, entries) in groups {
        let entries: Vec<_> = entries
            .iter()
            .map(|(name, choice)| format!("{name} = {}", lua_value(choice)))
            .collect();
        let _ = writeln!(text, "  {group} = {{ {} }},", entries.join(", "));
    }
    text.push_str("}\n");
    text
}

fn lua_value(choice: &Choice) -> String {
    match choice {
        Choice::Text(text) => {
            let mut quoted = String::from("\"");
            for c in text.chars() {
                match c {
                    '"' | '\\' => {
                        quoted.push('\\');
                        quoted.push(c);
                    }
                    '\n' => quoted.push_str("\\n"),
                    c if c.is_control() => {
                        let _ = write!(quoted, "\\{}", u32::from(c));
                    }
                    c => quoted.push(c),
                }
            }
            quoted.push('"');
            quoted
        }
        Choice::Number(number) => {
            if number.fract() == 0.0 && number.abs() < 1e15 {
                format!("{}", *number as i64)
            } else {
                format!("{number}")
            }
        }
        Choice::Flag(flag) => flag.to_string(),
    }
}

/// Lays the table of `settings.lua` over that of `init.lua`.
pub(crate) fn lay_over(base: &Table, over: &Table) -> mlua::Result<()> {
    for pair in over.pairs::<Value, Value>() {
        let (key, value) = pair?;
        match (base.get::<Value>(key.clone())?, value) {
            (Value::Table(inner), Value::Table(value)) => lay_over(&inner, &value)?,
            (_, value) => base.set(key, value)?,
        }
    }
    Ok(())
}

/// The names of the themes: those in `themes/` and those that come with
/// Extilon, sorted.
#[must_use]
pub fn themes(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        theme::BUILTIN.iter().map(|(name, _)| (*name).to_owned()).collect();
    if let Ok(entries) = fs::read_dir(dir.join("themes")) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(name) = name.strip_suffix(".lua")
                && !name.is_empty()
            {
                names.push(name.to_owned());
            }
        }
    }
    names.sort();
    names.dedup();
    names
}

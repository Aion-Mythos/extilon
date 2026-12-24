// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads typed values out of a Lua table and reports what does not fit.

use std::ops::RangeInclusive;

use mlua::{Function, Table, Value};

use crate::ConfigError;
use crate::lua::one_line;

/// A table of settings. Remembers which ones were asked for, so that
/// [`Section::finish`] can point out misspelled names.
pub(crate) struct Section {
    /// Where the table is, such as `fetch.`; empty for the outermost one.
    path: String,
    table: Table,
    known: Vec<&'static str>,
    /// How many entries without a name were asked for.
    items: usize,
}

impl Section {
    pub(crate) fn new(path: &str, table: Table) -> Self {
        Self { path: path.to_owned(), table, known: Vec::new(), items: 0 }
    }

    fn get(&mut self, name: &'static str) -> Result<Value, ConfigError> {
        self.known.push(name);
        self.table.get(name).map_err(one_line)
    }

    /// An error about the table as a whole.
    pub(crate) fn error(&self, text: &str) -> ConfigError {
        ConfigError::new(format!("{}{text}", self.path.replace('.', ": ")))
    }

    fn wrong(&self, name: &str, wanted: &str, found: &Value) -> ConfigError {
        let found = match found {
            Value::String(text) => format!("\"{}\"", text.to_string_lossy()),
            Value::Integer(number) => number.to_string(),
            Value::Number(number) => number.to_string(),
            other => other.type_name().to_owned(),
        };
        ConfigError::new(format!("{}{name} must be {wanted}, not {found}", self.path))
    }

    pub(crate) fn string(&mut self, name: &'static str) -> Result<Option<String>, ConfigError> {
        match self.get(name)? {
            Value::Nil => Ok(None),
            Value::String(text) => Ok(Some(text.to_string_lossy())),
            other => Err(self.wrong(name, "a text", &other)),
        }
    }

    /// Like [`Self::string`], but `false` gives an empty text.
    pub(crate) fn string_or_false(
        &mut self,
        name: &'static str,
    ) -> Result<Option<String>, ConfigError> {
        match self.get(name)? {
            Value::Nil => Ok(None),
            Value::Boolean(false) => Ok(Some(String::new())),
            Value::String(text) => Ok(Some(text.to_string_lossy())),
            other => Err(self.wrong(name, "a text or false", &other)),
        }
    }

    pub(crate) fn boolean(&mut self, name: &'static str) -> Result<Option<bool>, ConfigError> {
        match self.get(name)? {
            Value::Nil => Ok(None),
            Value::Boolean(value) => Ok(Some(value)),
            other => Err(self.wrong(name, "true or false", &other)),
        }
    }

    pub(crate) fn number(
        &mut self,
        name: &'static str,
        range: RangeInclusive<f64>,
    ) -> Result<Option<f64>, ConfigError> {
        let value = self.get(name)?;
        let number = match value {
            Value::Nil => return Ok(None),
            Value::Integer(number) => number as f64,
            Value::Number(number) => number,
            _ => f64::NAN,
        };
        if range.contains(&number) {
            return Ok(Some(number));
        }
        let wanted = format!("a number from {} to {}", range.start(), range.end());
        Err(self.wrong(name, &wanted, &value))
    }

    /// One of a few names, each of which stands for a value.
    pub(crate) fn choice<T: Copy>(
        &mut self,
        name: &'static str,
        choices: &[(&str, T)],
    ) -> Result<Option<T>, ConfigError> {
        let value = self.get(name)?;
        if value.is_nil() {
            return Ok(None);
        }
        let text = value.as_string().map(|text| text.to_string_lossy());
        if let Some((_, choice)) = choices.iter().find(|(name, _)| text.as_deref() == Some(name)) {
            return Ok(Some(*choice));
        }
        let names: Vec<_> = choices.iter().map(|(name, _)| format!("\"{name}\"")).collect();
        Err(self.wrong(name, &names.join(" or "), &value))
    }

    pub(crate) fn section(&mut self, name: &'static str) -> Result<Option<Self>, ConfigError> {
        match self.get(name)? {
            Value::Nil => Ok(None),
            Value::Table(table) => Ok(Some(Self::new(&format!("{}{name}.", self.path), table))),
            other => Err(self.wrong(name, "a table", &other)),
        }
    }

    /// The tables in this one that have no name.
    pub(crate) fn items(&mut self) -> Result<Vec<Self>, ConfigError> {
        let mut items = Vec::new();
        for value in self.table.sequence_values::<Value>() {
            let place = format!("{}{}", self.path, items.len() + 1);
            match value.map_err(one_line)? {
                Value::Table(table) => items.push(Self::new(&format!("{place}."), table)),
                other => return Err(self.wrong(&place, "a table", &other)),
            }
        }
        self.items = items.len();
        Ok(items)
    }

    /// Every entry as a pair of its name and a text.
    pub(crate) fn texts(self) -> Result<Vec<(String, String)>, ConfigError> {
        let mut texts = Vec::new();
        for pair in self.table.pairs::<Value, Value>() {
            let (name, value) = pair.map_err(one_line)?;
            let name = name.to_string().unwrap_or_default();
            match value {
                Value::String(text) => texts.push((name, text.to_string_lossy())),
                other => return Err(self.wrong(&name, "a text", &other)),
            }
        }
        // Lua has no order of its own.
        texts.sort();
        Ok(texts)
    }

    pub(crate) fn strings(
        &mut self,
        name: &'static str,
    ) -> Result<Option<Vec<String>>, ConfigError> {
        let wanted = "a list of texts";
        let table = match self.get(name)? {
            Value::Nil => return Ok(None),
            Value::Table(table) => table,
            other => return Err(self.wrong(name, wanted, &other)),
        };
        let items = table.sequence_values::<Value>().map(|item| match item.map_err(one_line)? {
            Value::String(text) => Ok(text.to_string_lossy()),
            other => Err(self.wrong(name, wanted, &other)),
        });
        items.collect::<Result<_, _>>().map(Some)
    }

    pub(crate) fn functions(&mut self, name: &'static str) -> Result<Vec<Function>, ConfigError> {
        let wanted = "a list of functions";
        let table = match self.get(name)? {
            Value::Nil => return Ok(Vec::new()),
            Value::Table(table) => table,
            other => return Err(self.wrong(name, wanted, &other)),
        };
        let items = table.sequence_values::<Value>().map(|item| match item.map_err(one_line)? {
            Value::Function(function) => Ok(function),
            other => Err(self.wrong(name, wanted, &other)),
        });
        items.collect()
    }

    /// Fails if the table has a setting that nobody asked for.
    pub(crate) fn finish(self) -> Result<(), ConfigError> {
        for pair in self.table.pairs::<Value, Value>() {
            let (key, _) = pair.map_err(one_line)?;
            if key.as_usize().is_some_and(|index| (1..=self.items).contains(&index)) {
                continue;
            }
            let key = key.to_string().unwrap_or_default();
            if !self.known.contains(&key.as_str()) {
                return Err(ConfigError::new(format!("unknown setting {}{key}", self.path)));
            }
        }
        Ok(())
    }
}

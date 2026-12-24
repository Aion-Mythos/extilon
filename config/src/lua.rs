// SPDX-License-Identifier: GPL-3.0-or-later
//! Runs Lua code without letting it take the terminal down.

use std::cell::Cell;
use std::path::Path;

use mlua::{Function, HookTriggers, Lua, LuaOptions, StdLib, Table, Value, VmState};

use crate::ConfigError;

/// How often the hook below runs, and how often it may run before a script
/// counts as stuck. Together about half a second of computing.
const HOOK_STEPS: u32 = 10_000;
const HOOK_LIMIT: u32 = 5_000;

/// Creates a Lua state in which `require` finds the files in `dir`.
pub(crate) fn state(dir: &Path) -> Result<Lua, ConfigError> {
    // ALL_SAFE leaves out `debug` and `ffi`, which can crash the process.
    let lua = Lua::new_with(StdLib::ALL_SAFE, LuaOptions::default()).map_err(one_line)?;
    let setup = || -> mlua::Result<()> {
        // Compiled code does not run hooks, so an endless loop would get past
        // the limit. A configuration is far too small to need compiling.
        lua.load("jit.off()").exec()?;
        let package: Table = lua.globals().get("package")?;
        package.set("path", format!("{}/?.lua", dir.display()))?;
        package.set("cpath", "")?;
        let calls = Cell::new(0);
        lua.set_hook(HookTriggers::new().every_nth_instruction(HOOK_STEPS), move |_, _| {
            calls.set(calls.get() + 1);
            if calls.get() > HOOK_LIMIT {
                return Err(mlua::Error::runtime("the script does not come to an end"));
            }
            Ok(VmState::Continue)
        })
    };
    setup().map_err(one_line)?;
    Ok(lua)
}

/// Runs a file that has to return a table.
pub(crate) fn run(lua: &Lua, name: &str, source: &str) -> Result<Table, ConfigError> {
    // The @ marks a file name, which Lua then puts in front of its messages.
    let result: Value = lua.load(source).set_name(format!("@{name}")).eval().map_err(one_line)?;
    match result {
        Value::Table(table) => Ok(table),
        other => Err(ConfigError::new(format!(
            "{name}: must return a table, but returned {}",
            other.type_name()
        ))),
    }
}

/// Calls a function that returns a label and a text, or only a text.
pub(crate) fn call_custom(function: &Function) -> (String, String) {
    match function.call::<(Option<String>, Option<String>)>(()) {
        Ok((Some(label), Some(text))) => (label, text),
        Ok((Some(text), None)) => (String::new(), text),
        Ok((None, _)) => (String::new(), String::new()),
        Err(error) => ("Error".into(), one_line(error).to_string()),
    }
}

/// Shortens an error of Lua, which has a stack trace, to its first line.
#[expect(clippy::needless_pass_by_value, reason = "makes it usable in map_err")]
pub(crate) fn one_line(error: mlua::Error) -> ConfigError {
    let text = match &error {
        // The message inside, without "syntax error:" in front of it.
        mlua::Error::SyntaxError { message, .. } => message.clone(),
        mlua::Error::RuntimeError(message) => message.clone(),
        mlua::Error::CallbackError { cause, .. } => cause.to_string(),
        other => other.to_string(),
    };
    ConfigError::new(text.lines().next().unwrap_or("unknown error"))
}

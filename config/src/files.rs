// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the files are, and the ones a new user starts with.

use std::path::{Path, PathBuf};
use std::{env, fs, io};

use crate::{ConfigError, theme};

const INIT: &str = include_str!("../lua/init.lua");
const TYPES: &str = include_str!("../lua/extilon.lua");
const LUARC: &str = include_str!("../lua/luarc.json");

/// The directory of the configuration, `~/.config/extilon` unless
/// `XDG_CONFIG_HOME` says otherwise.
#[must_use]
pub fn directory() -> PathBuf {
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|path| path.is_absolute());
    absolute("XDG_CONFIG_HOME")
        .or_else(|| Some(absolute("HOME")?.join(".config")))
        .unwrap_or_else(|| PathBuf::from("/etc/xdg"))
        .join("extilon")
}

/// Writes the example configuration, the themes and the definitions for
/// editors, but only on the first start. Later starts change nothing, so a
/// file that the user deleted stays deleted.
///
/// # Errors
///
/// Fails if the directory cannot be written. Extilon works without it.
pub fn install_defaults(dir: &Path) -> io::Result<()> {
    if dir.exists() {
        return Ok(());
    }
    fs::create_dir_all(dir.join("themes"))?;
    fs::create_dir_all(dir.join("types"))?;
    for (name, source) in theme::BUILTIN {
        fs::write(dir.join(format!("themes/{name}.lua")), source)?;
    }
    fs::write(dir.join("types/extilon.lua"), TYPES)?;
    fs::write(dir.join(".luarc.json"), LUARC)?;
    fs::write(dir.join("init.lua"), INIT)
}

/// Reads a file, or gives `None` if it does not exist.
pub(crate) fn read_optional(path: &Path) -> Result<Option<String>, ConfigError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ConfigError::new(format!("cannot read {}: {error}", path.display()))),
    }
}

/// Resolves a path from the configuration: `~/` is the home directory, and
/// anything else is relative to `dir`.
pub(crate) fn expand(dir: &Path, path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), env::var_os("HOME")) {
        (Some(rest), Some(home)) => Path::new(&home).join(rest),
        _ => dir.join(path),
    }
}

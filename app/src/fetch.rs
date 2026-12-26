// SPDX-License-Identifier: GPL-3.0-or-later
//! The fetch: facts about the computer, written into the terminal itself.
//!
//! The lines become ordinary rows of the grid, so they scroll away like any
//! other output. The shell knows nothing about them.

use std::sync::Arc;
use std::{env, fs, process, thread};

use extilon_config::{Config, FETCH_MODULES, FetchLogo};
use extilon_core::cell::{Action, ImageTile};
use extilon_core::grid::Row;
use extilon_core::terminal::Terminal;
use extilon_procwatch::System;
use extilon_render::Logo;

use crate::desktop;

/// Where the renderer finds the logo of Extilon.
const BUILTIN_LOGO: &str = ":/extilon/logo.png";
/// Drawn instead of the picture if there is none, or it cannot be loaded.
const ASCII_LOGO: [&str; 10] = [
    r"\\\\            ////",
    r" \\\\          //// ",
    r"  \\\\        ////  ",
    r"   \\\\      ////   ",
    r"    \\\\    ////    ",
    r"    ////    \\\\    ",
    r"   ////      \\\\   ",
    r"  ////        \\\\  ",
    r" ////          \\\\ ",
    r"////            \\\\",
];
const LOGO_COLS: usize = 20;
/// Column where the text starts beside the logo.
const TEXT_COL: usize = LOGO_COLS + 3;
/// Below this width the text needs the room of the logo.
const COLS_FOR_LOGO: usize = 64;

/// A line of the fetch.
#[derive(Debug, Clone, PartialEq, Default)]
struct Line {
    label: String,
    text: String,
    action: Option<Action>,
}

impl Line {
    fn new(label: &str, text: impl Into<String>) -> Self {
        Self { label: label.into(), text: text.into(), action: None }
    }
}

/// Everything the fetch shows, ready to be laid out for any width.
#[derive(Debug)]
pub(crate) struct Fetch {
    lines: Vec<Line>,
    logo: FetchLogo,
}

/// The picture that the renderer has to draw for these settings.
pub(crate) fn logo(config: &Config) -> Logo {
    let path = match &config.fetch.logo {
        FetchLogo::File(path) => path.to_string_lossy().into_owned(),
        FetchLogo::Builtin => BUILTIN_LOGO.into(),
        FetchLogo::Ascii | FetchLogo::Hidden => String::new(),
    };
    Logo { path, cols: LOGO_COLS as u16, rows: ASCII_LOGO.len() as u16 }
}

impl Fetch {
    /// Collects the facts and runs the user's own functions. Can take a while,
    /// so call it on a thread of its own.
    pub(crate) fn gather(config: &Config) -> Self {
        let system = System::gather();
        let shown = FETCH_MODULES.iter().filter(|name| !config.fetch.hidden.contains(name));
        let mut lines: Vec<Line> = shown.flat_map(|name| module(name, &system, config)).collect();
        if config.fetch.has_custom {
            let custom = Config::custom_lines(&extilon_config::directory());
            lines.extend(custom.iter().map(|(label, text)| Line::new(label, text)));
        }
        Self { lines, logo: config.fetch.logo.clone() }
    }

    /// Lays the fetch out in rows of `cols` cells.
    pub(crate) fn rows(&self, cols: usize) -> Vec<Row> {
        let label_width = self.lines.iter().map(|line| line.label.chars().count()).max();
        let label_width = label_width.unwrap_or(0);
        let text_width = self.lines.iter().map(|line| line.text.chars().count()).max();
        let needed = label_width + 2 + text_width.unwrap_or(0);
        // The logo only comes along if nothing beside it has to be cut off.
        let with_logo =
            self.logo != FetchLogo::Hidden && cols >= COLS_FOR_LOGO.max(TEXT_COL + needed);
        let logo_rows = if with_logo { ASCII_LOGO.len() } else { 0 };
        // The extra row separates the fetch from the prompt.
        let height = logo_rows.max(self.lines.len()) + 1;
        let text_col = if with_logo { TEXT_COL } else { 0 };

        // A terminal of its own already knows about colours and wide
        // characters. Without autowrap it cuts long lines off, so it is as
        // wide as the longest one.
        let mut canvas = Terminal::new(height, cols.max(needed), 0);
        canvas.feed(b"\x1b[?7l");
        if with_logo {
            for (row, art) in ASCII_LOGO.iter().enumerate() {
                let (left, right) = art.split_at(LOGO_COLS / 2);
                let line = format!("\x1b[{};1H\x1b[34m{left}\x1b[35m{right}", row + 1);
                canvas.feed(line.as_bytes());
            }
        }
        // Centred, because the logo is often higher.
        let first = logo_rows.saturating_sub(self.lines.len()) / 2;
        for (row, Line { label, text, action }) in (first..).zip(&self.lines) {
            let style = if action.is_some() { "\x1b[4m" } else { "" };
            // A line break would leave the place that belongs to this line.
            let text = text.replace(['\n', '\r'], " ");
            let place = format!("\x1b[{};{}H", row + 1, text_col + 1);
            let line =
                format!("{place}\x1b[0;1;34m{label:label_width$}\x1b[0m  {style}{text}\x1b[0m");
            canvas.feed(line.as_bytes());
        }

        let mut rows: Vec<Row> = (0..height).map(|row| canvas.grid().row(row).clone()).collect();
        if with_logo && self.logo != FetchLogo::Ascii {
            add_picture(&mut rows);
        }
        for (row, line) in rows[first..].iter_mut().zip(&self.lines) {
            if let Some(action) = &line.action {
                add_action(row, text_col + label_width + 2, action);
            }
        }
        rows.into_iter().flat_map(|row| wrap(row, cols)).collect()
    }
}

/// Wraps a row that is too wide, the way the terminal would have. When the pane
/// grows, the terminal joins the parts again.
fn wrap(mut row: Row, cols: usize) -> Vec<Row> {
    row.cells.truncate(row.used().max(1));
    let mut parts = Vec::new();
    while row.cells.len() > cols {
        let rest = row.cells.split_off(cols.max(1));
        parts.push(Row { cells: std::mem::replace(&mut row.cells, rest), wrapped: true });
    }
    parts.push(row);
    parts
}

/// Marks the cells of the logo as parts of the picture. Their text stays, for
/// the case that the picture cannot be loaded.
fn add_picture(rows: &mut [Row]) {
    for (row, cells) in rows.iter_mut().take(ASCII_LOGO.len()).enumerate() {
        for (col, cell) in cells.cells.iter_mut().take(LOGO_COLS).enumerate() {
            cell.extra_mut().image = Some(ImageTile { col: col as u16, row: row as u16 });
        }
    }
}

fn add_action(row: &mut Row, from: usize, action: &Action) {
    let action = Arc::new(action.clone());
    let used = row.used();
    for cell in row.cells.iter_mut().take(used).skip(from) {
        cell.extra_mut().action = Some(Arc::clone(&action));
    }
}

/// The lines of a module: usually one, several for graphics cards, and none
/// if the fact is not known.
fn module(name: &str, system: &System, config: &Config) -> Vec<Line> {
    let known = |label: &str, text: &Option<String>| text.as_ref().map(|t| Line::new(label, t));
    let line = match name {
        "os" => known("OS", &system.os),
        "kernel" => known("Kernel", &system.kernel),
        "desktop" => known("Desktop", &system.desktop),
        "uptime" => system.uptime.map(|seconds| Line::new("Uptime", duration(seconds))),
        "packages" => {
            system.packages.map(|count| Line::new("Packages", format!("{count} (pacman)")))
        }
        "cpu" => known("CPU", &system.cpu),
        "gpu" => return system.gpus.iter().map(|gpu| Line::new("GPU", gpu)).collect(),
        "memory" => system.memory.map(|(used, total)| Line::new("Memory", share(used, total))),
        "disk" => system.disk.as_ref().map(|disk| Line {
            action: Some(Action::OpenDirectory(disk.mount.clone())),
            ..Line::new(&format!("Disk {}", disk.mount), share(disk.used, disk.total))
        }),
        "ip" => system.ip.map(|ip| Line {
            action: Some(Action::Copy(ip.to_string())),
            ..Line::new("Local IP", ip.to_string())
        }),
        "theme" => Some(Line::new("Theme", &config.theme.name)),
        "font" => {
            Some(Line::new("Font", format!("{} {} pt", config.font.family, config.font.size)))
        }
        "renderer" => Some(Line::new("Renderer", renderer())),
        _ => None,
    };
    line.into_iter().collect()
}

/// The backend that Qt Quick uses. The window may not exist yet, so this
/// follows the same variables as Qt does.
fn renderer() -> String {
    let variable = |name| env::var(name).unwrap_or_default().to_lowercase();
    let backend = match (&*variable("QT_QUICK_BACKEND"), &*variable("QSG_RHI_BACKEND")) {
        ("software", _) => "software",
        (_, "vulkan") => "Vulkan",
        (_, "") if desktop::has_vulkan() => "Vulkan",
        _ => "OpenGL",
    };
    format!("Qt Quick, {backend}")
}

fn share(used: u64, total: u64) -> String {
    const GIB: f64 = (1u64 << 30) as f64;
    let percent = used as f64 / total.max(1) as f64 * 100.0;
    format!("{:.1} of {:.1} GiB ({percent:.0}%)", used as f64 / GIB, total as f64 / GIB)
}

fn duration(seconds: u64) -> String {
    let (days, hours, minutes) = (seconds / 86400, seconds / 3600 % 24, seconds / 60 % 60);
    let parts = [(days, "d"), (hours, "h"), (minutes, "min")];
    let shown = parts.iter().filter(|(count, _)| *count > 0);
    let text: Vec<String> = shown.map(|(count, unit)| format!("{count} {unit}")).collect();
    if text.is_empty() { "less than a minute".into() } else { text.join(" ") }
}

/// Opens a directory in Oyster, if that is installed. Returns false if not.
pub(crate) fn open_in_oyster(directory: &str) -> bool {
    let path = env::var_os("PATH").unwrap_or_default();
    let Some(program) = env::split_paths(&path)
        .map(|dir| dir.join("oyster"))
        .find(|file| fs::metadata(file).is_ok_and(|meta| meta.is_file()))
    else {
        return false;
    };
    let null = process::Stdio::null;
    let child = process::Command::new(program).arg(directory).stdin(null()).stdout(null()).spawn();
    let Ok(mut child) = child else { return false };
    // Without someone waiting for it, it would stay as a zombie when it ends.
    thread::spawn(move || child.wait());
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fetch(logo: FetchLogo) -> Fetch {
        let ip =
            Line { action: Some(Action::Copy("10.0.0.2".into())), ..Line::new("IP", "10.0.0.2") };
        Fetch { lines: vec![Line::new("Kernel", "7.3\n"), ip], logo }
    }

    fn text(row: &Row) -> String {
        let mut text = String::new();
        row.cells.iter().for_each(|cell| cell.push_text(&mut text));
        text.trim_end().to_owned()
    }

    #[test]
    fn a_narrow_terminal_gets_only_text() {
        let rows = fetch(FetchLogo::Builtin).rows(40);
        assert_eq!(
            rows.iter().map(text).collect::<Vec<_>>(),
            ["Kernel  7.3", "IP      10.0.0.2", ""]
        );
        // The action covers the address and nothing else.
        let clickable = |row: &Row| {
            let action = |cell: &extilon_core::cell::Cell| {
                cell.extra.as_ref().is_some_and(|extra| extra.action.is_some())
            };
            (row.cells.iter().position(action), row.cells.iter().filter(|c| action(c)).count())
        };
        assert_eq!(clickable(&rows[1]), (Some(8), 8));
        assert_eq!(clickable(&rows[0]), (None, 0));
    }

    #[test]
    fn the_logo_stands_beside_the_text() {
        let has_picture =
            |rows: &[Row]| rows[0].cells[0].extra.as_ref().is_some_and(|e| e.image.is_some());
        let rows = fetch(FetchLogo::Builtin).rows(80);
        assert_eq!(rows.len(), ASCII_LOGO.len() + 1);
        assert!(text(&rows[4]).ends_with("Kernel  7.3"));
        assert!(has_picture(&rows));
        let rows = fetch(FetchLogo::Ascii).rows(80);
        assert!(!has_picture(&rows) && text(&rows[0]).starts_with(r"\\\\"));
        assert_eq!(fetch(FetchLogo::Hidden).rows(80).len(), 3);
    }

    #[test]
    fn nothing_is_cut_off() {
        let long = Line::new("CPU", "x".repeat(50));
        let fetch = Fetch { lines: vec![Line::new("OS", "Arch"), long], logo: FetchLogo::Builtin };
        let has_picture = |rows: &[Row]| rows.iter().any(|row| row.cells[0].extra.is_some());
        // Too narrow for the logo beside 55 columns of text.
        assert!(!has_picture(&fetch.rows(70)));
        assert!(has_picture(&fetch.rows(80)));
        let rows = fetch.rows(30);
        let texts: Vec<_> = rows.iter().map(text).collect();
        assert_eq!(texts.len(), 4, "{texts:?}");
        assert!(rows[1].wrapped && !rows[2].wrapped);
        assert_eq!(texts[1].len() + texts[2].len(), "CPU  ".len() + 50);
    }

    #[test]
    fn numbers_are_readable() {
        assert_eq!(duration(90061), "1 d 1 h 1 min");
        assert_eq!(duration(30), "less than a minute");
        assert_eq!(share(1 << 30, 4 << 30), "1.0 of 4.0 GiB (25%)");
    }
}

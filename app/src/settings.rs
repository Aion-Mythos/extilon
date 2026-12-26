// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings in use, and the `Settings` object through which QML sees them.

use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use cxx_qt::Threading;
use cxx_qt_lib::{QList, QString, QVariant};
use extilon_config::choices::{self, Choice};
use extilon_config::{Config, FetchLogo, FetchShow, Theme};
use extilon_core::terminal::CursorShape;

use crate::desktop;
use crate::mux::object;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

        include!("cxx-qt-lib/qvariant.h");
        type QVariant = cxx_qt_lib::QVariant;

        include!("cxx-qt-lib/qlist.h");
        #[rust_name = "QListQVariant"]
        type QList_QVariant = cxx_qt_lib::QList<cxx_qt_lib::QVariant>;
    }

    #[auto_cxx_name]
    extern "RustQt" {
        #[qobject]
        #[qml_element]
        #[qml_singleton]
        #[qproperty(i32, revision)]
        #[qproperty(QString, error)]
        #[qproperty(QString, background)]
        #[qproperty(QString, foreground)]
        #[qproperty(QString, surface)]
        #[qproperty(QString, border)]
        #[qproperty(QString, muted)]
        #[qproperty(QString, accent)]
        #[qproperty(QString, warning)]
        #[qproperty(f64, dim)]
        #[qproperty(QListQVariant, layouts)]
        type Settings = super::SettingsRust;

        /// Fills in the properties and follows changes of the files.
        #[qinvokable]
        fn start(self: Pin<&mut Self>);

        /// The shortcut for an action, such as `new_tab`. `revision` only tells
        /// QML to ask again after a change.
        #[qinvokable]
        fn shortcut(self: &Self, action: &QString, revision: i32) -> QString;

        /// What the settings page shows: each setting by its key in
        /// `choices::KEYS`, as the configuration has it now, and whether the
        /// page has chosen it.
        #[qinvokable]
        fn page(self: &Self, revision: i32) -> QListQVariant;

        /// The themes, each with its `name` and a few `colors` to show.
        #[qinvokable]
        fn themes(self: &Self) -> QListQVariant;

        /// The names of the monospace fonts.
        #[qinvokable]
        fn fonts(self: &Self) -> QListQVariant;

        /// Chooses a setting on the page that is a name.
        #[qinvokable]
        fn choose_text(self: Pin<&mut Self>, key: &QString, value: &QString);

        /// Chooses a setting on the page that is a number.
        #[qinvokable]
        fn choose_number(self: Pin<&mut Self>, key: &QString, value: f64);

        /// Chooses a setting on the page that is on or off.
        #[qinvokable]
        fn choose_flag(self: Pin<&mut Self>, key: &QString, value: bool);

        /// Lets `init.lua` decide a setting again.
        #[qinvokable]
        fn reset(self: Pin<&mut Self>, key: &QString);

        /// Opens `init.lua` in the program that edits Lua files.
        #[qinvokable]
        fn open_init(self: Pin<&mut Self>);
    }

    impl cxx_qt::Threading for Settings {}
}

/// State of a [`ffi::Settings`]. The colours belong to the theme.
#[derive(Default)]
pub struct SettingsRust {
    /// Counts the changes, so that QML can react to any of them.
    revision: i32,
    /// What is wrong with the files, or nothing.
    error: QString,
    background: QString,
    foreground: QString,
    surface: QString,
    border: QString,
    muted: QString,
    accent: QString,
    warning: QString,
    /// How much panes without the focus fade.
    dim: f64,
    /// The layouts with a shortcut, each with its `name` and `keys`.
    layouts: QList<QVariant>,
}

/// The last configuration that was good, and what is wrong with the files.
struct State {
    config: Arc<Config>,
    error: String,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

/// Loads the files. If they are wrong, the settings so far stay in use.
pub(crate) fn load() {
    let loaded = Config::load(&extilon_config::directory());
    let mut state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    let before = state.take().map(|state| state.config);
    *state = Some(match loaded {
        Ok(config) => State { config: Arc::new(config), error: String::new() },
        Err(error) => State { config: before.unwrap_or_default(), error: error.to_string() },
    });
}

/// The settings in use.
pub(crate) fn current() -> Arc<Config> {
    let state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    state.as_ref().map(|state| Arc::clone(&state.config)).unwrap_or_default()
}

fn error() -> String {
    let state = STATE.lock().unwrap_or_else(PoisonError::into_inner);
    state.as_ref().map(|state| state.error.clone()).unwrap_or_default()
}

impl ffi::Settings {
    fn start(mut self: Pin<&mut Self>) {
        self.as_mut().publish();
        let thread = self.qt_thread();
        let watching = extilon_config::watch(extilon_config::directory(), move || {
            load();
            // Fails only while the window is closing.
            let _ = thread.queue(Self::publish);
        });
        if let Err(error) = watching {
            eprintln!("extilon: changes of the configuration go unnoticed: {error}");
        }
    }

    /// Copies the settings into the properties.
    fn publish(mut self: Pin<&mut Self>) {
        let config = current();
        let theme = &config.theme;
        let text = |color: &dyn std::fmt::Display| QString::from(&color.to_string());
        self.as_mut().set_background(text(&theme.palette.background));
        self.as_mut().set_foreground(text(&theme.palette.foreground));
        self.as_mut().set_surface(text(&theme.surface));
        self.as_mut().set_border(text(&theme.border));
        self.as_mut().set_muted(text(&theme.muted));
        self.as_mut().set_accent(text(&theme.accent));
        self.as_mut().set_warning(text(&theme.warning));
        self.as_mut().set_dim(config.dim);
        let mut layouts = QList::default();
        for (name, keys) in &config.layouts {
            let text = |text| QVariant::from(&QString::from(text));
            layouts.append(object(&[("name", text(name)), ("keys", text(keys))]));
        }
        self.as_mut().set_layouts(layouts);
        self.as_mut().set_error(QString::from(&error()));
        let revision = self.revision + 1;
        self.set_revision(revision);
    }

    fn page(&self, _revision: i32) -> QList<QVariant> {
        let config = current();
        let chosen = choices::load(&extilon_config::directory()).unwrap_or_default();
        let mut list = QList::default();
        for key in choices::KEYS {
            let value = match key {
                "theme" => text(&config.theme.name),
                "font.family" => text(&config.font.family),
                "font.size" => QVariant::from(&config.font.size),
                "cursor.shape" => text(match config.cursor.shape {
                    CursorShape::Block => "block",
                    CursorShape::Underline => "underline",
                    CursorShape::Bar => "bar",
                }),
                "cursor.blink" => QVariant::from(&config.cursor.blink),
                "padding" => QVariant::from(&f64::from(config.padding)),
                "panes.dim" => QVariant::from(&config.dim),
                "scrollback" => QVariant::from(&(config.scrollback as f64)),
                "fetch.show" => text(match config.fetch.show {
                    FetchShow::FirstTab => "first-tab",
                    FetchShow::EveryTab => "every-tab",
                    FetchShow::Never => "never",
                }),
                "fetch.logo" => text(match config.fetch.logo {
                    FetchLogo::Builtin => "extilon",
                    FetchLogo::Ascii => "ascii",
                    FetchLogo::Hidden => "none",
                    FetchLogo::File(_) => "file",
                }),
                _ => QVariant::default(),
            };
            list.append(object(&[
                ("key", text(key)),
                ("value", value),
                ("chosen", QVariant::from(&chosen.contains_key(key))),
            ]));
        }
        list
    }

    fn themes(&self) -> QList<QVariant> {
        let dir = extilon_config::directory();
        let mut list = QList::default();
        for name in choices::themes(&dir) {
            // A theme with a mistake is not offered.
            let Ok(theme) = Theme::load(&dir, &name) else { continue };
            let palette = &theme.palette;
            let mut colors = QList::<QVariant>::default();
            let shown = [palette.background, palette.foreground, theme.accent];
            for color in shown.iter().chain(&palette.colors[1..7]) {
                colors.append(text(&color.to_string()));
            }
            list.append(object(&[("name", text(&name)), ("colors", QVariant::from(&colors))]));
        }
        list
    }

    fn fonts(&self) -> QList<QVariant> {
        let mut list = QList::default();
        monospace_fonts().iter().for_each(|name| list.append(text(name)));
        list
    }

    fn choose_text(self: Pin<&mut Self>, key: &QString, value: &QString) {
        let key = key.to_string();
        // The logo of Extilon is what happens without a choice.
        let choice = match (key.as_str(), value.to_string().as_str()) {
            ("fetch.logo", "extilon") => None,
            ("fetch.logo", "none") => Some(Choice::Flag(false)),
            (_, value) => Some(Choice::Text(value.to_owned())),
        };
        self.write(&key, choice);
    }

    fn choose_number(self: Pin<&mut Self>, key: &QString, value: f64) {
        self.write(&key.to_string(), Some(Choice::Number(value)));
    }

    fn choose_flag(self: Pin<&mut Self>, key: &QString, value: bool) {
        self.write(&key.to_string(), Some(Choice::Flag(value)));
    }

    fn reset(self: Pin<&mut Self>, key: &QString) {
        self.write(&key.to_string(), None);
    }

    /// Writes a choice. The watcher notices the file and loads it.
    fn write(self: Pin<&mut Self>, key: &str, choice: Option<Choice>) {
        if let Err(error) = choices::set(&extilon_config::directory(), key, choice) {
            self.set_error(QString::from(&error.to_string()));
        }
    }

    fn open_init(mut self: Pin<&mut Self>) {
        let dir = extilon_config::directory();
        if let Err(error) = extilon_config::install_defaults(&dir) {
            self.as_mut().set_error(QString::from(&error.to_string()));
        }
        let address = format!("file://{}", dir.join("init.lua").display());
        if desktop::open_link(&QString::from(&address)) != 0 {
            let text = format!("Nothing opens {}", dir.join("init.lua").display());
            self.as_mut().set_error(QString::from(&text));
        }
    }

    fn shortcut(&self, action: &QString, _revision: i32) -> QString {
        let action = action.to_string();
        let config = current();
        let found = config.keys.iter().find(|(name, _)| *name == action);
        found.map(|(_, keys)| QString::from(keys)).unwrap_or_default()
    }
}

fn text(text: &str) -> QVariant {
    QVariant::from(&QString::from(text))
}

/// The families of the monospace fonts, as fontconfig lists them, sorted.
fn monospace_fonts() -> Vec<String> {
    let output = std::process::Command::new("fc-list").args([":spacing=mono", "family"]).output();
    let Ok(output) = output else { return Vec::new() };
    let text = String::from_utf8_lossy(&output.stdout);
    // A font with several names lists them separated by commas.
    let mut names: Vec<String> = text
        .lines()
        .filter_map(|line| line.split(',').next())
        .map(|name| name.trim().replace('\\', ""))
        .filter(|name| !name.is_empty() && !name.contains("Emoji"))
        .collect();
    names.sort_by_key(|name| name.to_lowercase());
    names.dedup();
    names
}

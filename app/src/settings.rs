// SPDX-License-Identifier: GPL-3.0-or-later
//! The settings in use, and the `Settings` object through which QML sees them.

use std::pin::Pin;
use std::sync::{Arc, Mutex, PoisonError};

use cxx_qt::Threading;
use cxx_qt_lib::{QList, QString, QVariant};
use extilon_config::Config;

use crate::mux::object;

#[cxx_qt::bridge]
mod ffi {
    unsafe extern "C++" {
        include!("cxx-qt-lib/qstring.h");
        type QString = cxx_qt_lib::QString;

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

    fn shortcut(&self, action: &QString, _revision: i32) -> QString {
        let action = action.to_string();
        let config = current();
        let found = config.keys.iter().find(|(name, _)| *name == action);
        found.map(|(_, keys)| QString::from(keys)).unwrap_or_default()
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Extilon, a terminal emulator for Wayland.
//!
//! `main` first looks at the command (`cli.rs`), and most of them are done
//! after that. The rest is for a window.
//!
//! The shells of a window run in this process, in a server of its own, until
//! the user keeps the session: then they move to the daemon `extilon-mux`.
//! `main` connects to one of them (`client.rs`) and starts Qt. Everything after that is driven by the window
//! in `qml/Main.qml`, which asks `Mux` (`mux.rs`) for the tabs and panes, and
//! shows each pane in a `TerminalView` (`view.rs`).

mod cli;
mod client;
mod desktop;
mod fetch;
mod keymap;
mod mux;
mod settings;
mod view;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QString, QUrl};

fn main() {
    match cli::run() {
        Ok(Some(window)) => open_window(window),
        Ok(None) => {}
        Err(error) => {
            eprintln!("extilon: {error}");
            std::process::exit(1);
        }
    }
}

fn open_window((place, session, start): cli::Window) {
    extilon_render::warm_up_fonts();
    std::thread::spawn(desktop::warm_up_graphics);
    if let Err(error) = extilon_config::install_defaults(&extilon_config::directory()) {
        eprintln!("extilon: cannot write an example configuration: {error}");
    }
    settings::load();

    // The shell needs about as long to start as Qt does, so both start at once.
    mux::attach(place, session, start);

    let mut app = desktop::new_application();
    if let Some(mut app) = app.as_mut() {
        app.as_mut().set_application_name(&QString::from("Extilon"));
    }
    // This is the Wayland app ID, which window rules and icons go by.
    QGuiApplication::set_desktop_file_name(&QString::from("extilon"));

    let mut engine = QQmlApplicationEngine::new();
    if let Some(mut engine) = engine.as_mut() {
        // Without a window there would be no way to quit. The engine has
        // already printed what is wrong.
        engine.as_mut().on_object_creation_failed(|_, _| std::process::exit(1)).release();
        engine.load(&QUrl::from("qrc:/qt/qml/org/extilon/qml/Main.qml"));
    }
    desktop::share_graphics();
    let code = app.as_mut().map_or(1, |app| app.exec());
    // The window has to go before Qt does, and exit() skips destructors.
    drop(engine);
    drop(app);
    std::process::exit(code);
}

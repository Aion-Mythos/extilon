// SPDX-License-Identifier: GPL-3.0-or-later
//! Extilon, a terminal emulator for Wayland.
//!
//! `main` starts the first shell, then Qt. Everything after that is driven by
//! the window in `qml/Main.qml`, whose tabs are `TerminalView`s (`view.rs`)
//! that each own a shell (`session.rs`).

mod desktop;
mod fetch;
mod keymap;
mod session;
mod settings;
mod view;
mod worker;

use cxx_qt_lib::{QGuiApplication, QQmlApplicationEngine, QString, QUrl};

fn main() {
    extilon_render::warm_up_fonts();
    std::thread::spawn(desktop::warm_up_graphics);
    if let Err(error) = extilon_config::install_defaults(&extilon_config::directory()) {
        eprintln!("extilon: cannot write an example configuration: {error}");
    }
    settings::load();

    // The shell needs about as long to start as Qt does, so both start at
    // once. If it fails, the view tries again and reports the error.
    if let Ok(session) = view::start_session(true) {
        view::set_first_session(session);
    }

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

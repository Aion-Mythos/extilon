// SPDX-License-Identifier: GPL-3.0-or-later
//! Builds the bridges between Rust and QML, and compiles the QML itself.

use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    let render = std::env::var("DEP_EXTILON_RENDER_INCLUDE").expect("extilon-render sets this");
    let mut qml: Vec<_> = std::fs::read_dir("qml")
        .expect("the qml directory exists")
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| path.extension().is_some_and(|ext| ext == "qml"))
        .collect();
    // The order of a directory listing is random, and builds should not be.
    qml.sort();

    CxxQtBuilder::new_qml_module(QmlModule::new("org.extilon").qml_files(qml))
        .qt_module("Quick")
        .include_dir(render)
        .include_dir("cpp")
        .file("src/settings.rs")
        .file("src/view.rs")
        .file("src/mux.rs")
        .file("src/desktop.rs")
        .cpp_file("cpp/desktop.cpp")
        .qrc("assets/assets.qrc")
        .build();
    println!("cargo::rerun-if-changed=qml");
    println!("cargo::rerun-if-changed=cpp");
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Compiles the shaders and the C++ half of the item.

use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo sets OUT_DIR"));
    let qt = pkg_config::Config::new()
        .cargo_metadata(false)
        .atleast_version("6.6")
        .probe("Qt6Quick")
        .expect("Qt 6 with Qt Quick is needed (pacman -S qt6-declarative)");
    let tools = PathBuf::from(
        pkg_config::get_variable("Qt6Core", "libexecdir").expect("Qt6Core.pc names its tools"),
    );
    let resources = compile_shaders(&out, &tools);

    let mut cc = cxx_build::bridge("src/bridge.rs");
    cc.file("cpp/grid_item.cpp").file(resources).include("cpp").includes(&qt.include_paths);
    // `rhi/qrhi.h` is not among the public headers. Qt keeps it in the folder
    // of the version, as `QtGui/6.12.1/QtGui/rhi/qrhi.h`, which CMake adds for
    // `Qt6::GuiPrivate`. That folder's headers also need QtCore's.
    for dir in &qt.include_paths {
        if dir.ends_with("QtGui") || dir.ends_with("QtCore") {
            let private = dir.join(&qt.version);
            cc.include(&private).include(private.join(dir.file_name().unwrap_or_default()));
        }
    }
    cc.std("c++20").compile("extilon-render-cpp");
    // C++ has to come before the libraries it needs, so Qt is named only now.
    qt.link_paths.iter().for_each(|dir| println!("cargo::rustc-link-search={}", dir.display()));
    qt.libs.iter().for_each(|lib| println!("cargo::rustc-link-lib={lib}"));

    // The app's build script reads this as DEP_EXTILON_RENDER_INCLUDE.
    let headers = Path::new(env!("CARGO_MANIFEST_DIR")).join("cpp");
    println!("cargo::metadata=include={}", headers.display());
    for path in ["src/bridge.rs", "cpp", "shaders"] {
        println!("cargo::rerun-if-changed={path}");
    }
}

/// Translates the shaders for every graphics API that Qt may choose, and packs
/// them into a C++ file.
fn compile_shaders(out: &Path, tools: &Path) -> PathBuf {
    // qsb is a user-facing tool, so it is in `bin` next to the others.
    let qsb = [tools.join("bin/qsb"), tools.join("qsb"), "/usr/lib/qt6/bin/qsb".into()]
        .into_iter()
        .find(|path| path.exists())
        .expect("qsb is needed (pacman -S qt6-shadertools)");
    for shader in ["grid.vert", "grid.frag"] {
        // -b makes the vertex shader usable with Qt Quick's batching.
        let batchable: &[&str] = if shader.ends_with("vert") { &["-b"] } else { &[] };
        run(Command::new(&qsb)
            .args(["--glsl", "100 es,120,150"])
            .args(batchable)
            .arg("-o")
            .arg(out.join(format!("{shader}.qsb")))
            .arg(Path::new("shaders").join(shader)));
    }
    let qrc = out.join("shaders.qrc");
    std::fs::copy("shaders/shaders.qrc", &qrc).expect("copying shaders.qrc");
    let cpp = out.join("qrc_shaders.cpp");
    run(Command::new(tools.join("rcc")).args(["--name", "shaders", "-o"]).arg(&cpp).arg(&qrc));
    cpp
}

fn run(command: &mut Command) {
    let status = command.status().unwrap_or_else(|e| panic!("starting {command:?}: {e}"));
    assert!(status.success(), "{command:?} failed");
}

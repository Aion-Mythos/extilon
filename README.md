# Extilon

A terminal emulator for Wayland, written in Rust with Qt Quick. It knows what
runs in its tabs: how much a program uses, which ports it listens on, whether it
runs as root, and whether closing the tab would break something.

## Build and install

On Arch Linux:

    sudo pacman -S --needed rust qt6-base qt6-declarative qt6-wayland qt6-svg \
        qt6-shadertools vulkan-headers luajit freetype2 harfbuzz fontconfig ttf-jetbrains-mono
    cargo build --release

The first build takes several minutes, most of it for the Qt bindings.

    install -Dm755 target/release/extilon ~/.local/bin/extilon
    install -Dm644 app/assets/extilon.desktop -t ~/.local/share/applications
    install -Dm644 app/assets/logo.svg ~/.local/share/icons/hicolor/scalable/apps/extilon.svg

Extilon draws with Vulkan if there is a driver for the graphics card
(`vulkan-intel`, `vulkan-radeon` or `nvidia-utils`), else with OpenGL.

## Configuration

The first start writes `~/.config/extilon/init.lua`, two themes and a file that
teaches editors with the Lua language server every setting. Changes apply when
you save. After a mistake the last good settings stay, and a line at the top of
the terminal says what is wrong.

## Keys

| Key | Action |
| --- | --- |
| Ctrl+Shift+T, Ctrl+Shift+W | New tab, close tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next tab, previous tab |
| Ctrl+Shift+C, Ctrl+Shift+V | Copy, paste |
| Shift+PgUp, Shift+PgDown | Scroll |
| Ctrl+Shift+F | Show the system information again |

Hold Shift to select text in a program that uses the mouse. Right-click a tab
for its process tree and to pause its program.

## The code

| Crate | Job |
| --- | --- |
| `pty` | Starts the shell and carries bytes both ways |
| `core` | Understands escape sequences and keeps the grid; no Qt |
| `layout` | The tree of panes in a tab; no Qt |
| `proto` | The messages between the daemon and its windows (not used by the window yet) |
| `procwatch` | Reads `/proc` and `/sys`; no Qt |
| `config` | Runs `init.lua` and checks it; no Qt |
| `render` | Turns the grid into one draw call for the scene graph |
| `app` | The window, tabs and menus, and everything that connects the rest |

A key press goes from `app/qml/Terminal.qml` to `app/src/view.rs`, is encoded in
`core/src/input`, and reaches the shell through `app/src/session.rs`. Output
comes back through the reader thread in `session.rs` into
`core/src/terminal`, and `render/src/painter.rs` draws it.

Known problems are in [docs/known-issues.md](docs/known-issues.md).

License: GPL-3.0-or-later.

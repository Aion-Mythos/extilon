# Extilon

A terminal emulator for Wayland, written in Rust with Qt Quick. It knows what
runs in its tabs: how much a program uses, which ports it listens on, whether it
runs as root, and whether closing the tab would break something. The shells
belong to a small daemon, so they keep running when the window closes.

## Install

On an up-to-date Arch Linux (x86-64), download
[extilon-0.1.0-1-x86_64.pkg.tar.zst](https://github.com/Aion-Mythos/extilon/releases/download/v0.1.0/extilon-0.1.0-1-x86_64.pkg.tar.zst)
and install it from the folder it is in:

    sudo pacman -U extilon-0.1.0-1-x86_64.pkg.tar.zst

Extilon is then in the application menu. `ttf-jetbrains-mono` has the default
font, and without it another monospace font is used. `sudo pacman -R extilon`
removes the app, but not `~/.config/extilon`.

## Build it yourself

    sudo pacman -S --needed rust qt6-base qt6-declarative qt6-shadertools \
        vulkan-headers luajit freetype2 harfbuzz fontconfig ttf-jetbrains-mono
    cargo build --release

The first build takes several minutes, most of it for the Qt bindings. Both
programs, `extilon` and `extilon-mux`, have to stay in the same folder.

`packaging/package.sh` makes the package from the last commit and puts it into
`dist/`, together with the source code and checksums.

Extilon draws with Vulkan if there is a driver for the graphics card
(`vulkan-intel`, `vulkan-radeon` or `nvidia-utils`), else with OpenGL.

## Sessions, tabs and panes

A session is a set of tabs, and a tab can be split into panes. Closing the window
only detaches it: the next `extilon` shows the same session again, with its
history and running programs. A session ends when its last shell does. Several
windows can show different sessions, or the same one. The daemon, `extilon-mux`,
starts by itself and ends with the last session. A reboot ends all of them.

    extilon                 # the session left last, or a new one
    extilon attach work     # the session "work", which is created if necessary
    extilon ls
    extilon kill work       # asks for --anyway if it would interrupt pacman
    extilon layout dev      # opens the panes in ~/.config/extilon/layouts/dev.lua

A layout is a pane, or a split with two or more panes or splits inside:

```lua
return {
  split = "right", ratio = 0.6,
  { cwd = "~/shop", command = "nvim ." },
  { split = "down", { cwd = "~/shop", command = "npm run dev" }, {} },
}
```

`keys = { layouts = { dev = "Ctrl+Alt+D" } }` in `init.lua` gives it a shortcut.

## Pictures

Programs can show pictures with the Kitty graphics protocol or with Sixel, so
yazi's previews, `timg`, `chafa` and `img2sixel` work. A picture belongs to the
cells it covers: it scrolls with the text and stays when the window is closed
and opened again.

## Configuration

The first start writes `~/.config/extilon/init.lua`, two themes and a file that
teaches editors with the Lua language server every setting. Changes apply when
you save. After a mistake the last good settings stay, and a line at the top of
the terminal says what is wrong.

## Keys

| Key | Action |
| --- | --- |
| Ctrl+Shift+T | New tab |
| Ctrl+Tab, Ctrl+Shift+Tab | Next tab, previous tab |
| Ctrl+Shift+D, Ctrl+Shift+E | Split right, split down |
| Alt+Arrows | Go to another pane |
| Alt+Shift+Arrows | Resize the pane, as dragging its edge does |
| Ctrl+Shift+Z | Let the pane fill the tab, or end that |
| Ctrl+Shift+W | Close the pane, and the tab with its last one |
| Ctrl+Shift+Q | Close the window and leave the session running |
| Ctrl+Shift+C, Ctrl+Shift+V | Copy, paste |
| Shift+PgUp, Shift+PgDown | Scroll |
| Ctrl+Shift+F | Show the system information again |

Hold Ctrl and click a link that a program printed, such as one from `ls
--hyperlink`, to open it. Hold Shift to select text in a program that uses the
mouse. Right-click a tab or
a pane for its process tree and to pause its program.

## The code

| Crate | Job |
| --- | --- |
| `pty` | Starts the shell and carries bytes both ways |
| `core` | Understands escape sequences and keeps the grid; no Qt |
| `layout` | The tree of panes in a tab; no Qt |
| `proto` | The messages between the daemon and its windows |
| `mux` | The daemon: owns the shells and a grid for each pane; no Qt |
| `procwatch` | Reads `/proc` and `/sys`; no Qt |
| `config` | Runs `init.lua` and layout files and checks them; no Qt |
| `render` | Turns the grid into one draw call for the scene graph |
| `app` | The window and the commands |

A key press goes from `app/qml/Terminal.qml` to `app/src/view.rs`, is encoded in
`core/src/input`, and `app/src/client.rs` sends it to the daemon, where
`mux/src/pane.rs` writes it to the shell. Output goes from there into a
`core/src/terminal`. What changed on the screen (`mirror.rs`) is sent to every
window that shows the pane, which applies it to a copy, and
`render/src/painter.rs` draws that.

`cargo run --release -p extilon-mux --example latency` measures what this way
through the daemon costs.

Known problems are in [docs/known-issues.md](docs/known-issues.md).

License: GPL-3.0-or-later.

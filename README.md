# Extilon

A terminal emulator for Wayland, written in Rust with Qt Quick. It knows what
runs in its tabs: how much a program uses, which ports it listens on, whether it
runs as root, and whether closing the tab would break something. A session you
keep runs on in a small daemon after its window closes, and the next window
lists it.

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

A session is a set of tabs, and a tab can be split into panes. A new window
starts its own session, which ends when the window closes, as in any other
terminal. Closing it asks first if that would interrupt a program on the guard
list, such as `pacman`.

To keep a session, press ☆ in the tab bar, or Keep running when closing the
window asks. Its shells move to the daemon, `extilon-mux`, which starts at that
moment, and they notice nothing: programs keep running, and the history stays.
The next window shows the kept sessions on a start page, and ⌂ in the tab bar
opens that page again. Several windows can show different kept sessions, or the
same one. The daemon ends with the last of them.

A reboot ends the programs, but not the list. The daemon remembers the tabs and
panes of each kept session and the folder of every shell. Open such a session
on the start page, and its shells start again in those folders. Forget removes
it.

    extilon                 # a new window with a session of its own
    extilon attach work     # the kept session "work", created if necessary
    extilon ls              # the kept sessions, and those saved before a reboot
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

⚙ in the tab bar, or Ctrl+comma, opens the settings page: the theme, the font,
the cursor, the space around the text, how much other panes fade, the history,
and the system information. Each change applies at once.

The page writes `~/.config/extilon/settings.lua`, which comes after `init.lua`,
so `init.lua` stays as you wrote it. Everything else, such as shortcuts and
layouts, is in `init.lua`. The first start writes it, two themes and a file that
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
| Ctrl+Shift+Q | Close the window, and a session that is not kept |
| Ctrl+Shift+C, Ctrl+Shift+V | Copy, paste |
| Shift+PgUp, Shift+PgDown | Scroll |
| Ctrl+Shift+F | Show the system information again |
| Ctrl+comma | Open the settings page, and close it |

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
| `proto` | The messages between the shells' server and its windows |
| `mux` | The server that owns the shells and a grid for each pane, in a window or as the daemon; no Qt |
| `procwatch` | Reads `/proc` and `/sys`; no Qt |
| `config` | Runs `init.lua` and layout files and checks them; no Qt |
| `render` | Turns the grid into one draw call for the scene graph |
| `app` | The window and the commands |

A key press goes from `app/qml/Terminal.qml` to `app/src/view.rs`, is encoded in
`core/src/input`, and `app/src/client.rs` sends it to the server of the
session, in the window's own process or in the daemon, where
`mux/src/pane.rs` writes it to the shell. Output goes from there into a
`core/src/terminal`. What changed on the screen (`mirror.rs`) is sent to every
window that shows the pane, which applies it to a copy, and
`render/src/painter.rs` draws that.

`cargo run --release -p extilon-mux --example latency` measures what this way
through the daemon costs.

Known problems are in [docs/known-issues.md](docs/known-issues.md).

License: GPL-3.0-or-later.

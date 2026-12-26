# Known issues

## Not checked yet

- Checked on Hyprland only, not on KDE Plasma.
- Sessions, panes and layouts were checked in a compositor without a screen, not
  yet in daily use on a real one.
- The glow around a pane with a program that runs as root was not seen for real,
  because the tests cannot become root.

## Package

- There is a package for Arch Linux only. Others have to build Extilon.
- The compiled QML uses internal parts of Qt, which can change with a new Qt 6.x.
  If Extilon does not start after such an update, it has to be built again.
- The package is not signed.

## Sessions and panes

- Kept sessions end with the daemon: at a reboot, or if `extilon-mux` crashes.
  Their tabs, panes and folders start again from the start page, but not the
  programs that ran in them. The list is written every 30 seconds, so a
  folder changed just before can be missing.
- A kept session cannot be taken back into a window. Its shells end when its
  tabs are closed, or with `extilon kill`.
- Shells that were kept stay children of the window that started them until
  it closes. `ps` shows them below it.
- Started by a systemd service, the daemon ends together with that service.
- After an update, a new window refuses the old daemon if the protocol has
  changed. Its sessions have to end first.
- A session has one tab in front, one focus and one zoom, in every window that
  shows it. A pane is as large as the smallest of these windows allows.
- `extilon attach` with a typing mistake creates a session of that name.
- The commands of a layout start before the window knows how large each pane is.
  What they print in the first moment is wrapped again afterwards, so columns
  such as those of `ls` can look broken.
- In a narrow pane, text beside the fetch's logo is cut off, and stays so when
  the pane grows. Ctrl+Shift+F shows it again.

## vttest

Version 2.7 (20251205), read screen by screen as text from the `core` and `pty`
crates, not in the window. Menus 1 (cursor movements), 2 (screen features), 3
(character sets) and 8 (insert and delete) are correct at 80 columns, and menus
1 and 2 also at 132, except:

- Menu 3, "Locking Shifts": the right-hand columns show `�`. They use single
  bytes above 127, which are not valid in UTF-8.
- The 132-column screens need a window that is already that wide.

Two things there look wrong but are not. In menu 3, "ISO Latin-1" shows ASCII
with a pound sign, because vttest asks a VT220 for the British set. In menu 2 at
132 columns, the tab test wraps one star, because vttest writes 133 columns.

The other menus were not run. Menu 4 needs lines of double size, see below.

## Start

- The first prompt appeared after 145 to 165 ms in 0.1.0, which still started the
  daemon. Measured with a plain zsh on an i7-1185G7 in power-saving mode. An
  empty Qt Quick window needs 93 ms there. The rest is mostly QML and the first
  picture of the grid. 0.2.0 starts no daemon, but was not measured again on
  that machine.
- With OpenGL (`QSG_RHI_BACKEND=opengl`, or no Vulkan driver) it takes about
  220 ms.
- The text of the tab bar appears just after the first frame. Qt has to list
  all installed fonts for it.

## Escape sequences

- Lines of double width or height (`ESC # 3` to `ESC # 6`) look normal.
- Switching to 132 columns clears the screen, but does not resize the window.
- The real Latin-1 set (`ESC - A`) is not supported. Programs use UTF-8 instead.
- Links from programs (OSC 8) open with Ctrl+click, but are not underlined
  while the mouse is over them. Only web, mail and local file links open.
- Programs can write to the clipboard (OSC 52) but not read it. This is on
  purpose: anything you `cat` could otherwise read it.
- The keypad has no application mode, and no codes of its own in the kitty
  keyboard protocol.
- In the kitty protocol, Ctrl+Shift with a symbol reports the shifted symbol as
  the key, because Qt does not tell which key it is on.

## Drawing

- Of the Kitty graphics protocol, animations, Unicode placeholders and pictures
  sent as files or shared memory are not supported. Programs that need
  placeholders, such as yazi inside tmux, show no picture. A picture also has
  no layer of its own: text printed over it replaces that part of it.
- Interlaced PNG files are refused.
- The pictures of one pane may take 256 MB together. Older ones are dropped,
  and the cells that showed them stay empty.
- Double, dashed and diagonal box lines come from the font, so they may not
  join up perfectly.
- The whole glyph texture is uploaded again when it grows, which happens at
  most three times.

## Processes

- The ports of programs that run as root are not shown, and such programs cannot
  be paused. The kernel does not let other users do either.
- A tab in the background is not measured. It keeps its last state.

## Fetch

- Shown again with Ctrl+Shift+F, it goes above the last line of the prompt. A
  prompt of several lines is split, unless the shell marks it with OSC 133.
- If the shell prints a lot while it starts, the first fetch can land between
  those lines.
- Oyster is started with the mount point, but ignores it so far.

# Known issues

## Not checked yet

- vttest was not installed, so its cursor, screen and character-set tests have
  not run. The unit tests in `core` cover the same sequences one by one.
- nvim, yazi and less were not installed. btop, htop, vim and `git log` (with
  `more` as its pager) were checked by hand.
- Checked on Hyprland only, not on KDE Plasma.

## Start

- The first prompt appears after 165 to 180 ms, not the planned 150 ms. Measured
  with a plain zsh on an i7-1185G7 in power-saving mode. An empty Qt Quick
  window needs 93 ms there. The rest is mostly QML, the Vulkan device and the
  first picture of the grid.
- With OpenGL (`QSG_RHI_BACKEND=opengl`, or no Vulkan driver) it takes about
  220 ms.
- The text of the tab bar appears just after the first frame. Qt has to list
  all installed fonts for it.

## Escape sequences

- Lines of double width or height (`ESC # 3` to `ESC # 6`) look normal.
- Switching to 132 columns clears the screen, but does not resize the window.
- Blinking text does not blink.
- Links from programs (OSC 8) are not clickable.
- Programs can write to the clipboard (OSC 52) but not read it. This is on
  purpose: anything you `cat` could otherwise read it.
- The keypad has no application mode, and no codes of its own in the kitty
  keyboard protocol.
- In the kitty protocol, Ctrl+Shift with a symbol reports the shifted symbol as
  the key, because Qt does not tell which key it is on.

## Drawing

- Double, dashed and diagonal box lines come from the font, so they may not
  join up perfectly.
- The whole glyph texture is uploaded again when a new character appears.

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

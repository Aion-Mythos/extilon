// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <QtCore/QString>

/// Asks for 8 bits per colour. Has to come before the application object.
void use_full_colors();

/// Puts text on the clipboard, or on the primary selection, which is what the
/// middle mouse button pastes.
void set_clipboard(const QString &text, bool primary);

/// The text on the clipboard or the primary selection.
QString clipboard(bool primary);

/// Opens an address in the default browser.
void open_url(const QString &url);

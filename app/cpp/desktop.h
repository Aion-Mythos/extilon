// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <QtCore/QString>
#include <QtGui/QGuiApplication>

#include <memory>

/// Whether a graphics card can be used through Vulkan. Can be called on any
/// thread.
bool has_vulkan();

/// Loads the Vulkan driver and opens the graphics card, which takes longer than
/// anything else at the start. Meant for a thread of its own.
void warm_up_graphics();

/// Lets the window draw with the card that `warm_up_graphics` has opened. Call
/// it after the window was created, but before the event loop runs.
void share_graphics();

/// Starts Qt. There can be only one application object.
std::unique_ptr<QGuiApplication> new_application();

/// Puts text on the clipboard, or on the primary selection, which is what the
/// middle mouse button pastes.
void set_clipboard(const QString &text, bool primary);

/// The text on the clipboard or the primary selection.
QString clipboard(bool primary);

/// Opens a web, mail or file address with the program the desktop chooses for
/// it. Returns 0 if that worked, 1 for other kinds of address, which are not
/// opened, and 2 if nothing could open it.
int open_link(const QString &address);

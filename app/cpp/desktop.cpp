// SPDX-License-Identifier: GPL-3.0-or-later
#include "desktop.h"

#include <QtCore/QUrl>
#include <QtGui/QClipboard>
#include <QtGui/QDesktopServices>
#include <QtGui/QGuiApplication>

static QClipboard::Mode mode(bool primary)
{
    return primary ? QClipboard::Selection : QClipboard::Clipboard;
}

void set_clipboard(const QString &text, bool primary)
{
    QGuiApplication::clipboard()->setText(text, mode(primary));
}

QString clipboard(bool primary)
{
    return QGuiApplication::clipboard()->text(mode(primary));
}

void open_url(const QString &url)
{
    QDesktopServices::openUrl(QUrl(url, QUrl::StrictMode));
}

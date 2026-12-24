// SPDX-License-Identifier: GPL-3.0-or-later
#pragma once

#include <QtQuick/QQuickItem>

#include "rust/cxx.h"

struct Painter;

/// The Qt Quick item that shows a terminal.
///
/// It holds a Rust `Painter`, which decides what to draw. This class only
/// hands the result to the scene graph, because that part of Qt can only be
/// used by deriving from its C++ classes.
class GridItem : public QQuickItem {
public:
    explicit GridItem(QQuickItem *parent = nullptr);
    ~GridItem() override;

    Painter &painter() { return *m_painter; }

protected:
    QSGNode *updatePaintNode(QSGNode *old, UpdatePaintNodeData *data) override;

private:
    rust::Box<Painter> m_painter;
};

/// Loads a PNG or SVG file, scaled to fit centred into width x height, as RGBA
/// with premultiplied alpha. Returns nothing if the file cannot be read.
rust::Vec<uint8_t> load_image(rust::Str path, uint32_t width, uint32_t height);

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
    explicit GridItem(QObject *parent = nullptr);
    ~GridItem() override;

    Painter &painter() { return *m_painter; }

    /// Asks Qt to draw a new frame. Many calls still give one frame.
    void request_frame() { update(); }

    /// Asks for a call of `fit` before the next frame.
    void request_fit() { polish(); }

    /// Called right before a frame if the size may have changed, however often
    /// it did. `scale` is the number of physical pixels per logical one.
    virtual void fit(double width, double height, double scale);

    /// Called with text from an input method: what is finished, and what is
    /// still being composed.
    virtual void composed(const QString &commit, const QString &preedit);

    QVariant inputMethodQuery(Qt::InputMethodQuery query) const override;

protected:
    void geometryChange(const QRectF &now, const QRectF &before) override;
    void itemChange(ItemChange change, const ItemChangeData &data) override;
    void updatePolish() override;
    void inputMethodEvent(QInputMethodEvent *event) override;
    QSGNode *updatePaintNode(QSGNode *old, UpdatePaintNodeData *data) override;

private:
    rust::Box<Painter> m_painter;
};

/// Loads a PNG or SVG file, scaled to fit centred into width x height, as RGBA
/// with premultiplied alpha. `pixels` must be transparent and have exactly that
/// size. Returns false if the file cannot be read.
bool load_image(rust::Str path, uint32_t width, uint32_t height, rust::Slice<uint8_t> pixels);

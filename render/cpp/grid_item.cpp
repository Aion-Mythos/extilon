// SPDX-License-Identifier: GPL-3.0-or-later
#include "grid_item.h"

#include <QtGui/QImageReader>
#include <QtGui/QInputMethodEvent>
#include <QtGui/QPainter>
#include <QtQuick/QQuickWindow>
#include <QtQuick/QSGGeometryNode>
#include <QtQuick/QSGMaterial>
#include <QtQuick/QSGMaterialShader>
#include <QtQuick/QSGTexture>

#include <rhi/qrhi.h>

#include <cstring>
#include <memory>
#include <vector>

#include "extilon-render/src/bridge.rs.h"

namespace {

// Must match the `Vertex` struct in bridge.rs.
const QSGGeometry::AttributeSet &vertexLayout()
{
    static const QSGGeometry::Attribute attributes[] = {
        QSGGeometry::Attribute::create(0, 2, QSGGeometry::FloatType, true),
        QSGGeometry::Attribute::create(1, 2, QSGGeometry::FloatType),
        QSGGeometry::Attribute::create(2, 4, QSGGeometry::UnsignedByteType),
        QSGGeometry::Attribute::create(3, 1, QSGGeometry::FloatType),
    };
    static const QSGGeometry::AttributeSet set = {4, sizeof(Vertex), attributes};
    return set;
}

class GridShader : public QSGMaterialShader {
public:
    GridShader()
    {
        setShaderFileName(VertexStage, QStringLiteral(":/extilon/shaders/grid.vert.qsb"));
        setShaderFileName(FragmentStage, QStringLiteral(":/extilon/shaders/grid.frag.qsb"));
    }

    bool updateUniformData(RenderState &state, QSGMaterial *, QSGMaterial *) override
    {
        char *data = state.uniformData()->data();
        bool changed = false;
        if (state.isMatrixDirty()) {
            const QMatrix4x4 matrix = state.combinedMatrix();
            std::memcpy(data, matrix.constData(), 64);
            changed = true;
        }
        if (state.isOpacityDirty()) {
            const float opacity = state.opacity();
            std::memcpy(data + 64, &opacity, 4);
            changed = true;
        }
        return changed;
    }

    void updateSampledImage(RenderState &state, int binding, QSGTexture **texture,
                            QSGMaterial *material, QSGMaterial *) override;
};

class GridMaterial : public QSGMaterial {
public:
    GridMaterial() { setFlag(Blending); }

    QSGMaterialType *type() const override
    {
        static QSGMaterialType type;
        return &type;
    }

    QSGMaterialShader *createShader(QSGRendererInterface::RenderMode) const override
    {
        return new GridShader;
    }

    int compare(const QSGMaterial *other) const override
    {
        const auto *a = atlas.get();
        const auto *b = static_cast<const GridMaterial *>(other)->atlas.get();
        return a == b ? 0 : (a < b ? -1 : 1);
    }

    std::unique_ptr<QSGTexture> atlas;
    /// New glyphs that still have to reach the texture, with their place.
    std::vector<std::pair<QPoint, QImage>> pending;
};

void GridShader::updateSampledImage(RenderState &state, int binding, QSGTexture **texture,
                                    QSGMaterial *material, QSGMaterial *)
{
    if (binding != 1)
        return;
    auto *grid = static_cast<GridMaterial *>(material);
    QSGTexture *atlas = grid->atlas.get();
    // First the whole image, if the texture is new, and then the parts on top.
    atlas->commitTextureOperations(state.rhi(), state.resourceUpdateBatch());
    if (!grid->pending.empty() && atlas->rhiTexture()) {
        QVarLengthArray<QRhiTextureUploadEntry, 4> entries;
        for (auto &[place, image] : grid->pending) {
            QRhiTextureSubresourceUploadDescription part(image);
            part.setDestinationTopLeft(place);
            entries.append(QRhiTextureUploadEntry(0, 0, part));
        }
        QRhiTextureUploadDescription upload;
        upload.setEntries(entries.cbegin(), entries.cend());
        state.resourceUpdateBatch()->uploadTexture(atlas->rhiTexture(), upload);
        grid->pending.clear();
    }
    *texture = atlas;
}

class GridNode : public QSGGeometryNode {
public:
    GridNode() : m_geometry(vertexLayout(), 0, 0, QSGGeometry::UnsignedIntType)
    {
        m_geometry.setDrawingMode(QSGGeometry::DrawTriangles);
        setGeometry(&m_geometry);
        setMaterial(&m_material);
    }

    bool hasAtlas() const { return m_material.atlas != nullptr; }

    void setVertices(rust::Slice<const Vertex> vertices)
    {
        const int count = int(vertices.size());
        if (count != m_geometry.vertexCount()) {
            m_geometry.allocate(count, count / 4 * 6);
            // Two triangles for each group of four corners.
            quint32 *index = m_geometry.indexDataAsUInt();
            for (quint32 first = 0; first < quint32(count); first += 4) {
                for (quint32 corner : {0, 1, 2, 2, 1, 3})
                    *index++ = first + corner;
            }
        }
        std::memcpy(m_geometry.vertexData(), vertices.data(), count * sizeof(Vertex));
        markDirty(DirtyGeometry);
    }

    /// Uploads the whole atlas, which is needed when it is new or has grown.
    void setAtlas(QQuickWindow *window, rust::Slice<const uint8_t> bytes, int size)
    {
        m_material.atlas.reset(
            window->createTextureFromImage(view(bytes, size).copy(), QQuickWindow::TextureHasAlphaChannel));
        // Glyphs are drawn at their exact size, so blending would only blur.
        m_material.atlas->setFiltering(QSGTexture::Nearest);
        m_material.pending.clear();
        markDirty(DirtyMaterial);
    }

    /// Uploads only the rectangle with the glyphs that a frame added, which is
    /// a few kilobytes instead of up to 64 MB.
    void updateAtlas(rust::Slice<const uint8_t> bytes, int size, const QRect &part)
    {
        m_material.pending.emplace_back(part.topLeft(), view(bytes, size).copy(part));
        markDirty(DirtyMaterial);
    }

private:
    /// The atlas in Rust's memory, without a copy.
    static QImage view(rust::Slice<const uint8_t> bytes, int size)
    {
        return QImage(bytes.data(), size, size, size * 4, QImage::Format_RGBA8888_Premultiplied);
    }

    QSGGeometry m_geometry;
    GridMaterial m_material;
};

} // namespace

// Has to be outside of any namespace. Without it, the linker drops resources
// that are part of a static library.
static void initShaders()
{
    Q_INIT_RESOURCE(shaders);
}

GridItem::GridItem(QObject *parent) : QQuickItem(qobject_cast<QQuickItem *>(parent)), m_painter(new_painter())
{
    initShaders();
    setFlag(ItemHasContents);
    setFlag(ItemAcceptsInputMethod);
}

GridItem::~GridItem() = default;

void GridItem::fit(double, double, double) { }

void GridItem::geometryChange(const QRectF &now, const QRectF &before)
{
    QQuickItem::geometryChange(now, before);
    polish();
}

void GridItem::itemChange(ItemChange change, const ItemChangeData &data)
{
    QQuickItem::itemChange(change, data);
    if (change == ItemDevicePixelRatioHasChanged)
        polish();
}

void GridItem::updatePolish()
{
    if (window())
        fit(width(), height(), window()->effectiveDevicePixelRatio());
}

void GridItem::composed(const QString &, const QString &) { }

void GridItem::inputMethodEvent(QInputMethodEvent *event)
{
    composed(event->commitString(), event->preeditString());
    event->accept();
}

QVariant GridItem::inputMethodQuery(Qt::InputMethodQuery query) const
{
    if (query != Qt::ImCursorRectangle)
        return QQuickItem::inputMethodQuery(query);
    // Tells the input method where to put its list of suggestions.
    const CursorArea area = m_painter->cursor_area();
    return QRectF(area.x, area.y, area.width, area.height);
}

QSGNode *GridItem::updatePaintNode(QSGNode *old, UpdatePaintNodeData *)
{
    auto *node = static_cast<GridNode *>(old);
    const bool isNew = node == nullptr;
    if (isNew)
        node = new GridNode;

    const qreal scale = window()->effectiveDevicePixelRatio();
    const QPointF origin = mapToScene(QPointF(0, 0)) * scale;
    const Frame frame = m_painter->paint(float(width() * scale), float(height() * scale),
                                         float(scale), float(origin.x()), float(origin.y()), isNew);
    if (frame.changed)
        node->setVertices(m_painter->vertices());
    if (frame.atlas_changed || !node->hasAtlas()) {
        node->setAtlas(window(), m_painter->atlas_bytes(), int(frame.atlas_size));
    } else if (frame.dirty_width > 0) {
        const QRect part(int(frame.dirty_x), int(frame.dirty_y), int(frame.dirty_width),
                         int(frame.dirty_height));
        node->updateAtlas(m_painter->atlas_bytes(), int(frame.atlas_size), part);
    }
    return node;
}

bool load_image(rust::Str path, uint32_t width, uint32_t height, rust::Slice<uint8_t> pixels)
{
    const QSize box{int(width), int(height)};
    QImageReader reader(QString::fromUtf8(path.data(), qsizetype(path.size())));
    // An SVG file is drawn at this size instead of being scaled afterwards.
    reader.setScaledSize(reader.size().scaled(box, Qt::KeepAspectRatio));
    const QImage picture = reader.read();
    if (picture.isNull() || box.isEmpty())
        return false;

    // Draws right into the memory of the caller.
    QImage canvas(pixels.data(), box.width(), box.height(), box.width() * 4,
                  QImage::Format_RGBA8888_Premultiplied);
    QPainter painter(&canvas);
    painter.drawImage((box.width() - picture.width()) / 2, (box.height() - picture.height()) / 2,
                      picture);
    return true;
}

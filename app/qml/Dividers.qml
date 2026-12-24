// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// The lines between the panes of the current tab, which the mouse can drag.
Item {
    id: area

    // Width of a physical pixel.
    required property real pixel
    readonly property list<var> lines: Mux.dividers(width, height, pixel, Mux.revision)

    Repeater {
        // Only the number, because a new list would replace the line that is
        // being dragged.
        model: area.lines.length

        Item {
            id: divider

            required property int index
            // Undefined for a moment when a pane closes.
            readonly property var info: area.lines[index]
            readonly property bool vertical: info?.vertical ?? false
            readonly property rect line: info?.line ?? Qt.rect(0, 0, 0, 0)
            readonly property rect mark: info?.mark ?? Qt.rect(0, 0, 0, 0)

            Rectangle {
                x: divider.line.x
                y: divider.line.y
                width: divider.line.width
                height: divider.line.height
                color: Settings.border
            }

            // The part along the pane in focus.
            Rectangle {
                x: divider.mark.x
                y: divider.mark.y
                width: divider.mark.width
                height: divider.mark.height
                color: Settings.accent
            }

            MouseArea {
                // A line of one pixel is hard to hit.
                readonly property real reach: 3

                x: divider.line.x - (divider.vertical ? reach : 0)
                y: divider.line.y - (divider.vertical ? 0 : reach)
                width: divider.line.width + (divider.vertical ? 2 * reach : 0)
                height: divider.line.height + (divider.vertical ? 0 : 2 * reach)
                cursorShape: divider.vertical ? Qt.SplitHCursor : Qt.SplitVCursor
                onPositionChanged: mouse => {
                    const at = mapToItem(area, mouse.x, mouse.y);
                    const whole = divider.info.whole;
                    const ratio = divider.vertical ? (at.x - whole.x) / whole.width : (at.y - whole.y) / whole.height;
                    Mux.setRatio(divider.info.index, ratio);
                }
            }
        }
    }
}

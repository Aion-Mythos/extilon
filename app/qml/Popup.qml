// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// A box on top of the window. Esc or a click outside closes it.
FocusScope {
    id: popup

    // Where the upper left corner should be, if there is room.
    property point at
    property alias boxWidth: box.width
    property alias boxHeight: box.height
    property alias boxX: box.x
    property alias boxY: box.y
    default property alias content: box.data

    signal closed

    anchors.fill: parent
    focus: true
    Keys.onEscapePressed: closed()

    MouseArea {
        anchors.fill: parent
        acceptedButtons: Qt.AllButtons
        onPressed: popup.closed()
        onWheel: wheel => wheel.accepted = true
    }

    Rectangle {
        id: box

        x: Math.max(4, Math.min(popup.at.x, popup.width - width - 4))
        y: Math.max(4, Math.min(popup.at.y, popup.height - height - 4))
        color: Settings.surface
        border.color: Qt.alpha(Settings.muted, 0.4)
        radius: 6

        // Clicks beside the content must not close the popup.
        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.AllButtons
        }
    }
}

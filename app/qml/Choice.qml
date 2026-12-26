// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// A button with words on it, for dialogs and pages.
Rectangle {
    id: choice

    property alias text: label.text
    property color accent: Settings.accent

    signal chosen

    width: Math.max(84, label.implicitWidth + 28)
    height: 30
    radius: 4
    activeFocusOnTab: true
    color: Qt.alpha(accent, mouse.containsMouse ? 0.35 : 0.2)
    border.width: activeFocus ? 2 : 0
    border.color: accent
    Accessible.role: Accessible.Button
    Accessible.name: text
    Accessible.onPressAction: chosen()
    Keys.onReturnPressed: chosen()
    Keys.onEnterPressed: chosen()
    Keys.onSpacePressed: chosen()

    Text {
        id: label

        anchors.centerIn: parent
        color: Settings.foreground
        font.pixelSize: 13
    }

    MouseArea {
        id: mouse

        anchors.fill: parent
        hoverEnabled: true
        onClicked: choice.chosen()
    }
}

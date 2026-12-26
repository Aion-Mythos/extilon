// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// A button that is only a symbol. `label` is its name for screen readers.
Item {
    id: button

    property alias text: symbol.text
    required property string label
    // Shown in the accent colour, for a state that is on.
    property bool active: false

    signal clicked

    Accessible.role: Accessible.Button
    Accessible.name: label
    Accessible.onPressAction: clicked()

    Text {
        id: symbol

        anchors.centerIn: parent
        color: button.active ? Settings.accent : mouse.containsMouse ? Settings.foreground : Settings.muted
        font.pixelSize: 17
    }

    MouseArea {
        id: mouse

        anchors.fill: parent
        hoverEnabled: true
        onClicked: button.clicked()
    }

    ToolTip {
        shown: mouse.containsMouse
        text: button.label
    }
}

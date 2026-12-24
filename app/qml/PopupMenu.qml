// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// A menu. Every entry has a `text` and a function `action`.
Popup {
    id: menu

    required property list<var> entries
    property int selected: -1

    function move(step) {
        selected = selected < 0 && step < 0 ? entries.length - 1 : (selected + step + entries.length) % entries.length;
    }

    boxWidth: 190
    boxHeight: column.height + 8
    Keys.onUpPressed: move(-1)
    Keys.onDownPressed: move(1)
    Keys.onReturnPressed: entries[selected]?.action()
    Keys.onEnterPressed: entries[selected]?.action()

    Column {
        id: column

        x: 4
        y: 4
        width: parent.width - 8

        Repeater {
            model: menu.entries

            Rectangle {
                id: entry

                required property int index
                required property var modelData

                width: column.width
                height: 28
                radius: 4
                color: index === menu.selected ? Qt.alpha(Settings.accent, 0.25) : "transparent"
                Accessible.role: Accessible.MenuItem
                Accessible.name: modelData.text
                Accessible.focused: index === menu.selected
                Accessible.onPressAction: modelData.action()

                Text {
                    anchors.verticalCenter: parent.verticalCenter
                    x: 10
                    text: entry.modelData.text
                    color: Settings.foreground
                    font.pixelSize: 13
                }

                MouseArea {
                    anchors.fill: parent
                    hoverEnabled: true
                    onEntered: menu.selected = entry.index
                    onClicked: entry.modelData.action()
                }
            }
        }
    }
}

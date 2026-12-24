// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// What programs use and listen on, for a tab or a single pane.
Row {
    id: details

    required property string meter
    required property var ports
    required property bool paused

    spacing: 6

    Text {
        anchors.verticalCenter: parent.verticalCenter
        visible: details.paused
        text: "Paused"
        color: Settings.warning
        font.pixelSize: 11
        font.bold: true
    }

    Text {
        anchors.verticalCenter: parent.verticalCenter
        visible: text && !details.paused
        text: details.meter
        color: Settings.muted
        font.pixelSize: 11
    }

    Repeater {
        // More would leave no room for the title.
        model: details.ports.slice(0, 2)

        Rectangle {
            id: chip

            required property string modelData

            width: address.width + 12
            height: 18
            radius: 9
            anchors.verticalCenter: parent?.verticalCenter
            color: Qt.alpha(Settings.accent, link.containsMouse ? 0.35 : 0.18)
            Accessible.role: Accessible.Link
            Accessible.name: "Open " + modelData
            Accessible.onPressAction: link.open()

            Text {
                id: address

                anchors.centerIn: parent
                text: chip.modelData
                color: Settings.accent
                font.pixelSize: 11
            }

            MouseArea {
                id: link

                function open() {
                    Qt.openUrlExternally("http://" + chip.modelData);
                }

                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                onClicked: open()
            }
        }
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// Asks before something important is interrupted. Return cancels, because
// that is the safe answer to a key pressed too early.
Popup {
    id: dialog

    property string text
    property var action

    at: Qt.point((width - boxWidth) / 2, (height - boxHeight) / 2)
    boxWidth: Math.min(420, width - 16)
    boxHeight: message.height + 78
    Accessible.role: Accessible.AlertMessage
    Accessible.name: message.text

    Text {
        id: message

        anchors {
            left: parent.left
            right: parent.right
            top: parent.top
            margins: 16
        }
        text: dialog.text + ". Close anyway?"
        textFormat: Text.PlainText
        wrapMode: Text.Wrap
        color: Settings.foreground
        font.pixelSize: 14
    }

    Row {
        anchors {
            right: parent.right
            bottom: parent.bottom
            margins: 12
        }
        spacing: 8

        Choice {
            id: cancel

            text: "Cancel"
            focus: true
            KeyNavigation.tab: confirm
            KeyNavigation.right: confirm
            onChosen: dialog.closed()
        }

        Choice {
            id: confirm

            text: "Close"
            accent: Settings.warning
            KeyNavigation.tab: cancel
            KeyNavigation.left: cancel
            onChosen: {
                const action = dialog.action;
                dialog.closed();
                action();
            }
        }
    }

    component Choice: Rectangle {
        id: choice

        property alias text: label.text
        property color accent: Settings.accent

        signal chosen

        width: 84
        height: 30
        radius: 4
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
}

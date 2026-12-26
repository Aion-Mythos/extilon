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
    // Offered beside closing when the session could run on instead.
    property var keep: null

    at: Qt.point((width - boxWidth) / 2, (height - boxHeight) / 2)
    boxWidth: Math.min(keep !== null ? 460 : 420, width - 16)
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
            KeyNavigation.tab: dialog.keep !== null ? keeping : confirm
            KeyNavigation.right: dialog.keep !== null ? keeping : confirm
            onChosen: dialog.closed()
        }

        Choice {
            id: keeping

            visible: dialog.keep !== null
            text: "Keep running"
            KeyNavigation.tab: confirm
            KeyNavigation.left: cancel
            KeyNavigation.right: confirm
            onChosen: {
                const keep = dialog.keep;
                dialog.closed();
                keep();
            }
        }

        Choice {
            id: confirm

            text: "Close"
            accent: Settings.warning
            KeyNavigation.tab: cancel
            KeyNavigation.left: dialog.keep !== null ? keeping : cancel
            onChosen: {
                const action = dialog.action;
                dialog.closed();
                action();
            }
        }
    }
}

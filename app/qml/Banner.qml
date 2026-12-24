// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// One line of text across the terminal. Hidden while there is no text.
Rectangle {
    property alias text: message.text
    property alias textColor: message.color

    width: parent.width
    height: 26
    visible: text !== ""
    Accessible.role: Accessible.AlertMessage
    Accessible.name: text

    Text {
        id: message

        anchors {
            fill: parent
            leftMargin: 12
            rightMargin: 12
        }
        verticalAlignment: Text.AlignVCenter
        textFormat: Text.PlainText
        elide: Text.ElideRight
        font.pixelSize: 13
    }
}

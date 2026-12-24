// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick

// One line of text across the terminal. Hidden while there is no text.
Rectangle {
    id: banner

    property string text
    property color textColor

    width: parent.width
    height: 26
    visible: text !== ""
    Accessible.role: Accessible.AlertMessage
    Accessible.name: text

    // The first Text makes Qt list every font of the system, which would delay
    // the first frame. So there is none until it is needed.
    Loader {
        active: banner.visible
        anchors {
            fill: parent
            leftMargin: 12
            rightMargin: 12
        }
        sourceComponent: Text {
            text: banner.text
            color: banner.textColor
            verticalAlignment: Text.AlignVCenter
            textFormat: Text.PlainText
            elide: Text.ElideRight
            font.pixelSize: 13
        }
    }
}

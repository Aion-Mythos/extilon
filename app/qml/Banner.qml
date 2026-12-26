// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick

// Text across the terminal, as high as it needs to be. Hidden while there is no text.
Rectangle {
    id: banner

    property string text
    property color textColor

    width: parent.width
    height: (content.item?.implicitHeight ?? 0) + 10
    visible: text !== ""
    Accessible.role: Accessible.AlertMessage
    Accessible.name: text

    // The first Text makes Qt list every font of the system, which would delay
    // the first frame. So there is none until it is needed.
    Loader {
        id: content

        active: banner.visible
        anchors {
            left: parent.left
            right: parent.right
            verticalCenter: parent.verticalCenter
            leftMargin: 12
            rightMargin: 12
        }
        sourceComponent: Text {
            width: content.width
            text: banner.text
            color: banner.textColor
            verticalAlignment: Text.AlignVCenter
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            font.pixelSize: 13
        }
    }
}

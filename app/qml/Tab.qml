// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// One tab: the title of its pane in focus, and what all of its panes together
// use and listen on.
Rectangle {
    id: tab

    // From `Mux.tabs`. Undefined for a moment while a tab closes.
    required property var info
    required property bool current
    readonly property string title: info?.title ?? ""

    signal selected
    signal closed
    signal menuRequested(point at)

    color: current ? Settings.background : mouse.containsMouse ? Qt.alpha(Settings.background, 0.5) : "transparent"
    // The root glow. It stays visible on tabs in the background.
    border.width: info?.root ? 2 : 0
    border.color: Settings.warning
    Accessible.role: Accessible.PageTab
    Accessible.name: title + (info?.root ? ", runs as root" : "") + (info?.paused ? ", paused" : "")
    Accessible.selected: current
    Accessible.onPressAction: selected()

    MouseArea {
        id: mouse

        anchors.fill: parent
        hoverEnabled: true
        acceptedButtons: Qt.LeftButton | Qt.MiddleButton | Qt.RightButton
        onPressed: event => {
            if (event.button === Qt.LeftButton)
                tab.selected();
        }
        onClicked: event => {
            if (event.button === Qt.RightButton)
                tab.menuRequested(Qt.point(event.x, tab.height));
            else if (event.button === Qt.MiddleButton)
                tab.closed();
        }
    }

    Rectangle {
        visible: tab.current && !tab.info?.root
        width: parent.width
        height: 2
        color: Settings.accent
    }

    Details {
        id: details

        anchors {
            right: close.left
            verticalCenter: parent.verticalCenter
        }
        // Only the current tab is measured, so other tabs have no numbers.
        meter: tab.current ? tab.info?.meter ?? "" : ""
        ports: tab.info?.ports ?? []
        paused: tab.info?.paused ?? false
    }

    Text {
        anchors {
            left: parent.left
            leftMargin: 12
            right: details.left
            rightMargin: 8
            verticalCenter: parent.verticalCenter
        }
        text: tab.title
        // A program chooses the title, so it must not be able to add markup.
        textFormat: Text.PlainText
        color: tab.current ? Settings.foreground : Settings.muted
        elide: Text.ElideRight
        font.pixelSize: 13
    }

    IconButton {
        id: close

        anchors.right: parent.right
        width: 28
        height: parent.height
        text: "×"
        label: "Close " + tab.title
        onClicked: tab.closed()
    }
}

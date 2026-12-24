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

    Row {
        id: details

        anchors {
            right: close.left
            verticalCenter: parent.verticalCenter
        }
        spacing: 6

        Text {
            visible: tab.info?.paused ?? false
            text: "Paused"
            color: Settings.warning
            font.pixelSize: 11
            font.bold: true
        }

        // Only the current tab is measured, so other tabs have no numbers.
        Text {
            visible: tab.current && text && !tab.info.paused
            text: tab.info?.meter ?? ""
            color: Settings.muted
            font.pixelSize: 11
        }

        Repeater {
            // More would leave no room for the title.
            model: tab.info?.ports.slice(0, 2)

            Rectangle {
                id: chip

                required property string modelData

                width: address.width + 12
                height: 18
                radius: 9
                anchors.verticalCenter: parent.verticalCenter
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

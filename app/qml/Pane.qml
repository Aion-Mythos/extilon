// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// A terminal in its place in the tab. If it shares the tab with others, a bar
// above it tells what its programs do, because the tab only has the sum.
Item {
    id: frame

    required property int pane
    readonly property alias view: terminal
    readonly property bool shared: Mux.hasNeighbours(pane, Mux.revision)
    readonly property bool focused: pane === Mux.focus

    signal menuRequested(point at)
    signal notice(string text)

    Rectangle {
        id: bar

        visible: frame.shared
        width: parent.width
        height: visible ? 22 : 0
        color: Settings.surface

        MouseArea {
            anchors.fill: parent
            acceptedButtons: Qt.LeftButton | Qt.RightButton
            onPressed: mouse => {
                Mux.focusPane(frame.pane);
                if (mouse.button === Qt.RightButton)
                    frame.menuRequested(mapToItem(null, mouse.x, mouse.y));
            }
        }

        Text {
            anchors {
                left: parent.left
                leftMargin: 8
                right: details.left
                rightMargin: 8
                verticalCenter: parent.verticalCenter
            }
            text: terminal.title
            // A program chooses the title, so it must not be able to add markup.
            textFormat: Text.PlainText
            color: frame.focused ? Settings.foreground : Settings.muted
            elide: Text.ElideRight
            font.pixelSize: 12
        }

        Details {
            id: details

            anchors {
                right: parent.right
                rightMargin: 8
                verticalCenter: parent.verticalCenter
            }
            meter: terminal.meter
            ports: terminal.ports
            paused: terminal.paused
        }
    }

    Terminal {
        id: terminal

        anchors {
            top: bar.bottom
            left: parent.left
            right: parent.right
            bottom: parent.bottom
        }
        pane: frame.pane
        onMenuRequested: at => frame.menuRequested(at)
        onNotice: text => frame.notice(text)
    }

    Rectangle {
        anchors.fill: parent
        visible: frame.shared && !frame.focused
        color: Settings.background
        opacity: Settings.dim
    }

    // The root glow, around the pane that it is about.
    Rectangle {
        anchors.fill: parent
        visible: frame.shared && terminal.root
        color: "transparent"
        border.width: 2
        border.color: Settings.warning
    }
}

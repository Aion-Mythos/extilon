// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// The page that a new window shows when sessions are kept or saved, like the
// first page of a browser: each of them to open again, or a new shell.
FocusScope {
    id: page

    signal closed

    Accessible.role: Accessible.Pane
    Accessible.name: "Saved sessions"
    Keys.onEscapePressed: closed()

    Rectangle {
        anchors.fill: parent
        color: Settings.background
    }

    // Clicks must not reach the terminal behind.
    MouseArea {
        anchors.fill: parent
    }

    Flickable {
        anchors.fill: parent
        contentHeight: content.height + 96
        clip: true

        Column {
            id: content

            width: Math.min(760, page.width - 48)
            x: (page.width - width) / 2
            y: Math.max(48, (page.height - height) / 3)
            spacing: 24

            Row {
                spacing: 16

                Image {
                    source: "qrc:/extilon/logo.png"
                    width: 56
                    height: 56
                    sourceSize: Qt.size(112, 112)
                    smooth: true
                }

                Column {
                    anchors.verticalCenter: parent.verticalCenter
                    spacing: 4

                    Text {
                        text: "Saved sessions"
                        color: Settings.foreground
                        font.pixelSize: 22
                        font.weight: Font.DemiBold
                    }

                    Text {
                        width: content.width - 72
                        text: Mux.saved.length > 0 ? "These keep running after their windows close. Open one again, or start with a new shell." : "None yet. Press ☆ in the tab bar to keep a session running after its window closes."
                        wrapMode: Text.Wrap
                        color: Settings.muted
                        font.pixelSize: 14
                    }
                }
            }

            Flow {
                width: content.width
                spacing: 12

                Repeater {
                    model: Mux.saved

                    Card {}
                }
            }

            Choice {
                id: fresh

                text: "New shell"
                focus: true
                onChosen: page.closed()
            }
        }
    }

    component Card: Rectangle {
        id: card

        required property var modelData
        required property int index

        width: (content.width - 24) / 3
        height: 150
        radius: 8
        color: Settings.surface
        border.width: hover.hovered || open.activeFocus || forget.activeFocus ? 1 : 0
        border.color: Settings.border
        Accessible.role: Accessible.Grouping
        Accessible.name: modelData.name + ", " + modelData.size + ", " + status.text

        HoverHandler {
            id: hover
        }

        Column {
            anchors {
                fill: parent
                margins: 14
            }
            spacing: 4

            Text {
                width: parent.width
                text: card.modelData.name
                elide: Text.ElideRight
                textFormat: Text.PlainText
                color: Settings.foreground
                font.pixelSize: 16
                font.weight: Font.DemiBold
            }

            Text {
                text: card.modelData.size
                color: Settings.muted
                font.pixelSize: 13
            }

            Text {
                id: status

                width: parent.width
                text: !card.modelData.running ? "Saved before a restart. Its shells start again in their folders." : card.modelData.windows > 0 ? "Open in another window" : "Running"
                wrapMode: Text.Wrap
                maximumLineCount: 2
                elide: Text.ElideRight
                color: card.modelData.running ? Settings.accent : Settings.muted
                font.pixelSize: 12
            }
        }

        Row {
            anchors {
                left: parent.left
                bottom: parent.bottom
                margins: 12
            }
            spacing: 8

            Choice {
                id: open

                text: "Open"
                height: 28
                onChosen: {
                    // Closing the page ends this card too.
                    Mux.openSaved(card.modelData.name);
                    page.closed();
                }
            }

            Choice {
                id: forget

                visible: !card.modelData.running
                text: "Forget"
                height: 28
                accent: Settings.muted
                onChosen: Mux.forget(card.modelData.name)
            }
        }
    }
}

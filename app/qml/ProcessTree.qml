// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// Every process in a pane, with what each one uses at the moment.
Popup {
    id: panel

    property Terminal view

    boxWidth: 380
    boxHeight: Math.min(list.contentHeight + 16, 420, height - 48)
    Component.onCompleted: {
        view.treeOpen = true;
        Mux.measure(view.pane);
    }
    Component.onDestruction: {
        if (view)
            view.treeOpen = false;
    }

    ListView {
        id: list

        anchors {
            fill: parent
            margins: 8
        }
        clip: true
        focus: true
        keyNavigationEnabled: true
        model: panel.view?.tree
        Accessible.role: Accessible.Tree
        Accessible.name: "Process tree"

        delegate: Item {
            id: line

            required property var modelData

            width: list.width
            height: 22
            Accessible.role: Accessible.TreeItem
            Accessible.name: modelData.name + ", " + modelData.usage

            Text {
                anchors {
                    left: parent.left
                    leftMargin: 4 + line.modelData.depth * 14
                    right: usage.left
                    rightMargin: 8
                    verticalCenter: parent.verticalCenter
                }
                text: line.modelData.name + "  " + line.modelData.pid
                textFormat: Text.PlainText
                color: Settings.foreground
                elide: Text.ElideRight
                font.pixelSize: 12
            }

            Text {
                id: usage

                anchors {
                    right: parent.right
                    rightMargin: 4
                    verticalCenter: parent.verticalCenter
                }
                text: line.modelData.usage
                color: Settings.muted
                font.pixelSize: 12
            }
        }
    }
}

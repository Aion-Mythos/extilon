// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// The row of tabs, with a button for a new one at its end, and on the right
// the buttons to keep the session and to see the saved ones.
Item {
    id: bar

    signal menuRequested(int index, point at)
    signal savedRequested
    signal settingsRequested

    Row {
        id: row

        height: parent.height

        Repeater {
            model: Mux.tabs.length

            Tab {
                id: tab

                required property int index

                info: Mux.tabs[index]
                current: index === Mux.current
                height: row.height
                width: Math.min(320, (bar.width - add.width - end.width) / Mux.tabs.length)
                onSelected: Mux.selectTab(index)
                onClosed: Mux.closeTab(index)
                onMenuRequested: at => bar.menuRequested(index, tab.mapToItem(null, at))
            }
        }

        IconButton {
            id: add

            text: "+"
            label: "New tab"
            height: row.height
            width: row.height
            onClicked: Mux.openTab()
        }
    }

    Row {
        id: end

        anchors.right: parent.right
        height: parent.height

        IconButton {
            text: Mux.kept ? "★" : "☆"
            label: Mux.kept ? "This session keeps running after the window closes" : "Keep this session running after the window closes"
            active: Mux.kept
            height: end.height
            width: end.height
            onClicked: {
                if (!Mux.kept)
                    Mux.keep();
            }
        }

        IconButton {
            text: "⌂"
            label: "Saved sessions"
            height: end.height
            width: end.height
            onClicked: bar.savedRequested()
        }

        IconButton {
            text: "⚙"
            label: "Settings (" + Settings.shortcut("settings", Settings.revision) + ")"
            height: end.height
            width: end.height
            onClicked: bar.settingsRequested()
        }
    }
}

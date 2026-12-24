// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// The row of tabs, with a button for a new one at its end.
Item {
    id: bar

    signal menuRequested(int index, point at)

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
                width: Math.min(320, (bar.width - add.width) / Mux.tabs.length)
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
}

// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// The row of tabs, with a button for a new one at its end.
Rectangle {
    id: bar

    required property Repeater views
    required property int current

    signal selected(int index)
    signal opened
    signal closed(TerminalView view)
    signal menuRequested(TerminalView view, point at)

    implicitHeight: 34
    color: Settings.surface

    Row {
        id: row

        height: parent.height

        Repeater {
            model: bar.views.count

            Tab {
                id: tab

                required property int index

                // Asks for the count so that QML looks again when a tab closes.
                view: bar.views.count > index ? bar.views.itemAt(index) as TerminalView : null
                current: index === bar.current
                height: row.height
                width: Math.min(320, (bar.width - add.width) / bar.views.count)
                onSelected: bar.selected(index)
                onClosed: bar.closed(view)
                onMenuRequested: at => bar.menuRequested(view, tab.mapToItem(null, at))
            }
        }

        IconButton {
            id: add

            text: "+"
            label: "New tab"
            height: row.height
            width: row.height
            onClicked: bar.opened()
        }
    }
}

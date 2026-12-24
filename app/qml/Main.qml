// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

Window {
    id: window

    property int current: 0
    readonly property TerminalView currentView: views.count > current ? views.itemAt(current) : null

    function openTab() {
        tabs.append({});
        current = tabs.count - 1;
    }

    function closeTab(index) {
        if (tabs.count === 1) {
            window.close();
            return;
        }
        tabs.remove(index);
        if (current > index || current === tabs.count)
            current--;
    }

    function cycle(step) {
        current = (current + step + tabs.count) % tabs.count;
    }

    width: 960
    height: 600
    visible: true
    color: "black"
    title: currentView?.title || "Extilon"
    onCurrentViewChanged: currentView?.forceActiveFocus()

    ListModel {
        id: tabs

        // Not a ListElement, because those are created later than bindings run.
        Component.onCompleted: append({})
    }

    Repeater {
        id: views

        model: tabs

        Terminal {
            required property int index

            anchors.fill: parent
            visible: index === window.current
            onExited: window.closeTab(index)
        }
    }

    Shortcut {
        sequence: "Ctrl+Shift+T"
        onActivated: window.openTab()
    }
    Shortcut {
        sequence: "Ctrl+Shift+W"
        onActivated: window.closeTab(window.current)
    }
    Shortcut {
        sequence: "Ctrl+Tab"
        onActivated: window.cycle(1)
    }
    Shortcut {
        sequence: "Ctrl+Shift+Tab"
        onActivated: window.cycle(-1)
    }
    Shortcut {
        sequence: "Ctrl+Shift+C"
        onActivated: window.currentView.copy()
    }
    Shortcut {
        sequence: "Ctrl+Shift+V"
        onActivated: window.currentView.paste(false)
    }
    Shortcut {
        sequence: "Shift+PgUp"
        onActivated: window.currentView.scrollPages(1)
    }
    Shortcut {
        sequence: "Shift+PgDown"
        onActivated: window.currentView.scrollPages(-1)
    }
}

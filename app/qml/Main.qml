// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// The window: a bar of tabs, the terminal of the current tab, and at most one
// popup (a menu, the process tree or a warning) on top.
Window {
    id: window

    property int current: 0
    readonly property TerminalView currentView: views.count > current ? views.itemAt(current) as TerminalView : null
    // The tab that the open popup is about.
    property TerminalView popupView: null
    property point popupAt
    // The user has seen the warning and wants to close the window anyway.
    property bool closeConfirmed: false
    // The first frame is on the screen.
    property bool started: false

    function openTab() {
        tabs.append({
            first: false
        });
        current = tabs.count - 1;
    }

    function indexOf(view) {
        for (let i = 0; i < views.count; i++) {
            if (views.itemAt(i) === view)
                return i;
        }
        return -1;
    }

    function closeTab(view) {
        const index = indexOf(view);
        if (index < 0)
            return;
        if (tabs.count === 1) {
            window.close();
            return;
        }
        if (popupView === view)
            closePopup();
        tabs.remove(index);
        if (current > index || current === tabs.count)
            current--;
    }

    // Closes a tab, but asks first if that would interrupt something.
    function requestClose(view) {
        const risk = view.closeRisk();
        if (risk)
            warn(risk, () => closeTab(view));
        else
            closeTab(view);
    }

    function warn(text, action) {
        popup.sourceComponent = warningPopup;
        popup.item.text = text;
        popup.item.action = action;
    }

    function openPopup(component, view, at) {
        popupView = view;
        popupAt = at;
        popup.sourceComponent = component;
    }

    function closePopup() {
        popup.sourceComponent = undefined;
        popupView = null;
        currentView?.forceActiveFocus();
    }

    function cycle(step) {
        current = (current + step + tabs.count) % tabs.count;
    }

    width: 960
    height: 640
    visible: true
    color: Settings.background
    title: currentView?.title || "Extilon"
    onFrameSwapped: started = true
    onCurrentViewChanged: currentView?.forceActiveFocus()
    onClosing: close => {
        if (closeConfirmed)
            return;
        const risks = [];
        for (let i = 0; i < views.count; i++)
            risks.push((views.itemAt(i) as TerminalView).closeRisk());
        const risk = risks.filter(text => text).join(", ");
        if (risk) {
            close.accepted = false;
            warn(risk, () => {
                closeConfirmed = true;
                window.close();
            });
        }
    }
    Component.onCompleted: {
        Settings.start();
        tabs.append({
            first: true
        });
    }

    ListModel {
        id: tabs
    }

    Rectangle {
        id: bar

        width: parent.width
        height: 34
        color: Settings.surface

        // The tabs have to wait for the first frame, because looking up their
        // font takes longer than everything else in it.
        Loader {
            anchors.fill: parent
            active: window.started
            sourceComponent: TabBar {
                terminals: views
                current: window.current
                onSelected: index => window.current = index
                onOpened: window.openTab()
                onClosed: view => window.requestClose(view)
                onMenuRequested: (view, at) => window.openPopup(tabMenu, view, at)
            }
        }
    }

    Item {
        id: area

        anchors {
            top: bar.bottom
            left: parent.left
            right: parent.right
            bottom: parent.bottom
        }

        Repeater {
            id: views

            model: tabs

            Terminal {
                id: view

                required property int index
                required property bool first

                firstTab: first
                anchors.fill: parent
                visible: index === window.current
                onExited: window.closeTab(view)
                onNotice: text => messages.show(text)
                onMenuRequested: at => window.openPopup(terminalMenu, view, at)
            }
        }

        Banner {
            id: messages

            function show(message) {
                text = message;
                hide.restart();
            }

            anchors.bottom: parent.bottom
            color: Settings.surface
            textColor: Settings.foreground

            Timer {
                id: hide

                interval: 4000
                onTriggered: messages.text = ""
            }
        }

        Banner {
            anchors.top: parent.top
            text: Settings.error ? "Configuration: " + Settings.error : ""
            color: Settings.warning
            textColor: Settings.background
        }
    }

    Loader {
        id: popup

        anchors.fill: parent
        focus: status === Loader.Ready
    }

    Component {
        id: tabMenu

        PopupMenu {
            at: window.popupAt
            entries: [
                {
                    text: "Process tree",
                    action: () => window.openPopup(processTree, window.popupView, window.popupAt)
                },
                {
                    text: window.popupView?.paused ? "Resume" : "Pause",
                    action: () => {
                        window.popupView.togglePause();
                        window.closePopup();
                    }
                },
                {
                    text: "Close",
                    action: () => {
                        const view = window.popupView;
                        window.closePopup();
                        window.requestClose(view);
                    }
                }
            ]
            onClosed: window.closePopup()
        }
    }

    Component {
        id: terminalMenu

        PopupMenu {
            at: window.popupAt
            entries: [
                {
                    text: "Copy",
                    action: () => {
                        window.popupView.copy();
                        window.closePopup();
                    }
                },
                {
                    text: "Paste",
                    action: () => {
                        window.popupView.paste(false);
                        window.closePopup();
                    }
                },
                {
                    text: "Show system info",
                    action: () => {
                        window.popupView.showFetch();
                        window.closePopup();
                    }
                }
            ]
            onClosed: window.closePopup()
        }
    }

    Component {
        id: processTree

        ProcessTree {
            view: window.popupView
            at: window.popupAt
            onClosed: window.closePopup()
        }
    }

    Component {
        id: warningPopup

        Warning {
            onClosed: window.closePopup()
        }
    }

    // Shortcuts would otherwise act on the terminal behind an open popup.
    component Action: Shortcut {
        required property string name

        sequence: Settings.shortcut(name, Settings.revision)
        enabled: sequence !== "" && popup.status === Loader.Null
    }

    Action {
        name: "new_tab"
        onActivated: window.openTab()
    }
    Action {
        name: "close_tab"
        onActivated: window.requestClose(window.currentView)
    }
    Action {
        name: "next_tab"
        onActivated: window.cycle(1)
    }
    Action {
        name: "previous_tab"
        onActivated: window.cycle(-1)
    }
    Action {
        name: "copy"
        onActivated: window.currentView.copy()
    }
    Action {
        name: "paste"
        onActivated: window.currentView.paste(false)
    }
    Action {
        name: "page_up"
        onActivated: window.currentView.scrollPages(1)
    }
    Action {
        name: "page_down"
        onActivated: window.currentView.scrollPages(-1)
    }
    Action {
        name: "fetch"
        onActivated: window.currentView.showFetch()
    }
}

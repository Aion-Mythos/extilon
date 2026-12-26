// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// The window: a bar of tabs, the panes of the current tab, and at most one
// popup (a menu, the process tree or a warning) on top.
//
// Which tabs and panes there are is up to `Mux`. Everything here only asks it
// for changes, and shows the result once it arrives.
Window {
    id: window

    // The pane that gets the keys.
    readonly property Terminal currentView: viewOf(Mux.focus, views.count)
    // The pane that the open popup is about.
    property Terminal popupView: null
    // The tab that the open menu is about.
    property int popupTab: 0
    property point popupAt
    // The first frame is on the screen.
    property bool started: false
    // Whether the list of saved sessions has come once. The start page only
    // opens by itself for the first one.
    property bool lookedForSaved: false
    // The session has ended, or the shells could not be reached: nothing
    // is left to ask about before the window closes.
    property bool ending: false
    // The window asked whether the session can end.
    property bool closingSession: false

    // `count` makes QML look again when there is another pane.
    function viewOf(pane, count) {
        for (let i = 0; i < count; i++) {
            const frame = views.itemAt(i) as Pane;
            if (frame?.pane === pane)
                return frame.view;
        }
        return null;
    }

    // Only adds and removes what is different, because a new view of a pane
    // would forget its selection and where it was scrolled to.
    function syncPanes() {
        for (let i = panes.count - 1; i >= 0; i--) {
            if (Mux.panes.includes(panes.get(i).pane))
                continue;
            if (popupView && popupView === (views.itemAt(i) as Pane)?.view)
                closePopup();
            panes.remove(i);
        }
        for (const pane of Mux.panes) {
            if (!viewOf(pane, views.count))
                panes.append({
                    pane: pane
                });
        }
    }

    function entry(text, action) {
        return {
            text: text,
            action: () => {
                window.closePopup();
                action();
            }
        };
    }

    // What the menus offer for a pane.
    function paneEntries(view) {
        const entries = [entry("Split right", () => Mux.split(view.pane, true)), entry("Split down", () => Mux.split(view.pane, false))];
        if (Mux.hasNeighbours(view.pane, Mux.revision))
            entries.push(entry(view.pane === Mux.focus && Mux.zoomed ? "End zoom" : "Zoom", () => Mux.zoomPane(view.pane)));
        entries.push(entry("Process tree", () => openPopup(processTree, view, popupAt)));
        entries.push(entry(view.paused ? "Resume" : "Pause", () => view.togglePause()));
        return entries;
    }

    function warn(text, action, keep) {
        popup.sourceComponent = warningPopup;
        popup.item.text = text;
        popup.item.action = action;
        popup.item.keep = keep ?? null;
    }

    function openPopup(component, view, at) {
        popupView = view;
        popupAt = at;
        popup.sourceComponent = component;
    }

    function showSaved() {
        settingsPage.active = false;
        Mux.lookForSaved();
        startPage.active = true;
    }

    function hideSaved() {
        startPage.active = false;
        currentView?.forceActiveFocus();
    }

    function toggleSettings() {
        startPage.active = false;
        settingsPage.active = !settingsPage.active;
        if (!settingsPage.active)
            currentView?.forceActiveFocus();
    }

    // A page covers the panes: the saved sessions or the settings.
    readonly property bool pageOpen: startPage.active || settingsPage.active

    function closePopup() {
        popup.sourceComponent = undefined;
        popupView = null;
        currentView?.forceActiveFocus();
    }

    function cycle(step) {
        Mux.selectTab((Mux.current + step + Mux.tabs.length) % Mux.tabs.length);
    }

    function measure() {
        Mux.measure(popupView?.treeOpen ? popupView.pane : 0);
    }

    width: 960
    height: 640
    visible: true
    color: Settings.background
    title: currentView?.title ?? "Extilon"
    onFrameSwapped: started = true
    // Shells that are not kept end with the window. A program on the guard
    // list is asked about first, the same way as when closing its tab.
    onClosing: close => {
        if (ending || Mux.kept || Mux.error !== "")
            return;
        close.accepted = false;
        closingSession = true;
        Mux.closeSession();
        giveUp.restart();
    }
    onCurrentViewChanged: {
        // An open popup keeps the keyboard, and gives it back when it closes.
        if (popup.status === Loader.Null && !pageOpen)
            currentView?.forceActiveFocus();
    }
    Component.onCompleted: {
        Settings.start();
        Mux.start();
        Mux.lookForSaved();
    }

    Connections {
        target: Mux

        function onPanesChanged() {
            window.syncPanes();
        }
        function onFocusChanged() {
            window.measure();
        }
        function onEnded() {
            window.ending = true;
            window.close();
        }
        function onRisky(reason) {
            giveUp.stop();
            // Only the whole session can be kept instead.
            const keep = Mux.kept ? null : () => {
                Mux.keep();
                window.ending = true;
                keepThenClose.restart();
            };
            window.warn(reason, () => Mux.closeAnyway(), window.closingSession ? keep : null);
            window.closingSession = false;
        }
        function onNotice(text) {
            messages.show(text);
        }
        function onSavedChanged() {
            if (!window.lookedForSaved && Mux.saved.length > 0)
                startPage.active = true;
            window.lookedForSaved = true;
        }
        function onKeptChanged() {
            if (startPage.active)
                Mux.lookForSaved();
            if (Mux.kept && window.started)
                messages.show("This session now keeps running after the window closes. New windows list it.");
        }
    }

    Connections {
        target: Settings

        function onRevisionChanged() {
            Mux.applySettings();
        }
    }

    // In case the shells of the window do not answer.
    Timer {
        id: giveUp

        interval: 2000
        onTriggered: {
            window.ending = true;
            window.close();
        }
    }

    // The session has to reach the daemon before the window takes its own
    // server down.
    Timer {
        id: keepThenClose

        interval: 100
        repeat: true
        onTriggered: {
            if (Mux.kept) {
                stop();
                window.close();
            }
        }
    }

    // Tabs that nobody looks at are not measured.
    Timer {
        interval: 1000
        repeat: true
        running: window.visibility !== Window.Minimized && window.visibility !== Window.Hidden
        onTriggered: window.measure()
    }

    ListModel {
        id: panes
    }

    Rectangle {
        id: bar

        // Above the panes, for the names of its buttons.
        z: 1
        width: parent.width
        height: 34
        color: Settings.surface

        // The tabs have to wait for the first frame, because looking up their
        // font takes longer than everything else in it.
        Loader {
            anchors.fill: parent
            active: window.started
            sourceComponent: TabBar {
                onSavedRequested: startPage.active ? window.hideSaved() : window.showSaved()
                onSettingsRequested: window.toggleSettings()
                onMenuRequested: (index, at) => {
                    const view = window.viewOf(Mux.tabs[index].focus, views.count);
                    window.popupTab = index;
                    window.openPopup(tabMenu, view, at);
                }
            }
        }
    }

    Item {
        id: area

        // Width of a physical pixel.
        readonly property real pixel: 1 / Screen.devicePixelRatio

        anchors {
            top: bar.bottom
            left: parent.left
            right: parent.right
            bottom: parent.bottom
        }

        Repeater {
            id: views

            model: panes

            Pane {
                id: frame

                readonly property rect place: Mux.place(pane, area.width, area.height, area.pixel, Mux.revision)

                x: place.x
                y: place.y
                width: place.width
                height: place.height
                visible: Mux.isShown(pane, Mux.revision)
                onNotice: text => messages.show(text)
                onMenuRequested: at => window.openPopup(terminalMenu, frame.view, at)
            }
        }

        Dividers {
            anchors.fill: parent
            pixel: area.pixel
        }

        Loader {
            id: startPage

            anchors.fill: parent
            active: false
            focus: active
            onLoaded: item.forceActiveFocus()
            sourceComponent: StartPage {
                onClosed: window.hideSaved()
            }
        }

        Loader {
            id: settingsPage

            anchors.fill: parent
            active: false
            focus: active
            onLoaded: item.forceActiveFocus()
            sourceComponent: SettingsPage {
                onClosed: window.toggleSettings()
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
            text: Mux.error || (Settings.error ? "Configuration: " + Settings.error : "")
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
            entries: [...window.paneEntries(window.popupView), window.entry("Close", () => Mux.closeTab(window.popupTab))]
            onClosed: window.closePopup()
        }
    }

    Component {
        id: terminalMenu

        PopupMenu {
            readonly property Terminal view: window.popupView

            at: window.popupAt
            entries: [window.entry("Copy", () => view.copy()), window.entry("Paste", () => view.paste(false)), window.entry("Show system info", () => view.showFetch()), ...window.paneEntries(view), window.entry("Close", () => Mux.closePane(view.pane))]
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
        property string name
        property bool usable: true

        sequence: Settings.shortcut(name, Settings.revision)
        enabled: usable && sequence !== "" && popup.status === Loader.Null && !window.pageOpen
    }

    Action {
        name: "new_tab"
        onActivated: Mux.openTab()
    }
    Instantiator {
        model: Settings.layouts

        Action {
            required property var modelData

            sequence: modelData.keys
            onActivated: Mux.openLayout(modelData.name)
        }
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
        name: "split_right"
        onActivated: Mux.split(Mux.focus, true)
    }
    Action {
        name: "split_down"
        onActivated: Mux.split(Mux.focus, false)
    }
    Action {
        name: "zoom"
        onActivated: Mux.zoomPane(Mux.focus)
    }
    Action {
        name: "close_pane"
        onActivated: Mux.closePane(Mux.focus)
    }
    Action {
        name: "detach"
        onActivated: window.close()
    }
    Instantiator {
        model: ["left", "right", "up", "down"]

        // Programs get these keys while there is only one pane.
        QtObject {
            id: arrow

            required property string modelData

            readonly property Action focus: Action {
                name: "focus_" + arrow.modelData
                usable: Mux.several
                onActivated: Mux.focusTowards(arrow.modelData)
            }
            readonly property Action resize: Action {
                name: "resize_" + arrow.modelData
                usable: Mux.several
                onActivated: Mux.grow(arrow.modelData)
            }
        }
    }
    Action {
        name: "copy"
        onActivated: window.currentView?.copy()
    }
    Action {
        name: "paste"
        onActivated: window.currentView?.paste(false)
    }
    Action {
        name: "page_up"
        onActivated: window.currentView?.scrollPages(1)
    }
    Action {
        name: "page_down"
        onActivated: window.currentView?.scrollPages(-1)
    }
    Action {
        name: "fetch"
        onActivated: window.currentView?.showFetch()
    }
    // Also while a page is open, to close it again.
    Shortcut {
        sequence: Settings.shortcut("settings", Settings.revision)
        enabled: sequence !== "" && popup.status === Loader.Null
        onActivated: window.toggleSettings()
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Window
import org.extilon

// A TerminalView with its keyboard and mouse connected.
TerminalView {
    id: view

    required property int pane

    signal menuRequested(point at)

    focus: true
    Component.onCompleted: start(pane)

    // `active` is false while another window has the keyboard.
    readonly property bool hasKeyboard: activeFocus && Window.active
    onHasKeyboardChanged: setFocused(hasKeyboard)

    Keys.onPressed: event => {
        blink.restart();
        setCursorOn(true);
        key(event.key, event.modifiers, event.text, event.isAutoRepeat ? 2 : 1);
        event.accepted = true;
    }
    Keys.onReleased: event => {
        // While a key is held, Qt also sends a release before every repeat.
        if (!event.isAutoRepeat)
            key(event.key, event.modifiers, event.text, 3);
        event.accepted = true;
    }

    Connections {
        target: Settings

        function onRevisionChanged() {
            view.applySettings();
        }
    }

    Timer {
        id: blink

        property bool on: true

        interval: 530
        repeat: true
        running: view.visible && view.hasKeyboard && view.cursorBlinks
        onRunningChanged: view.setCursorOn(true)
        onTriggered: {
            on = !on;
            view.setCursorOn(on);
        }
    }

    // Blinking text, at the pace most terminals use. It runs only while some
    // is in view, and also without the keyboard, unlike the cursor.
    Timer {
        property bool off: false

        interval: 600
        repeat: true
        running: view.visible && view.textBlinks
        onRunningChanged: off = false
        onTriggered: {
            off = !off;
            view.setBlinkOff(off);
        }
    }

    MouseArea {
        property int clicks: 0
        property double lastPress: 0
        property point lastPlace

        anchors.fill: parent
        acceptedButtons: Qt.LeftButton | Qt.MiddleButton | Qt.RightButton
        hoverEnabled: true
        cursorShape: view.overLink ? Qt.PointingHandCursor : Qt.IBeamCursor

        onPressed: mouse => {
            const moved = Math.abs(mouse.x - lastPlace.x) + Math.abs(mouse.y - lastPlace.y);
            const quick = Date.now() - lastPress < Application.styleHints.mouseDoubleClickInterval;
            clicks = quick && moved < 6 ? clicks % 3 + 1 : 1;
            lastPress = Date.now();
            lastPlace = Qt.point(mouse.x, mouse.y);
            view.forceActiveFocus();
            Mux.focusPane(view.pane);
            // Programs that use the mouse get the right button as well.
            if (!view.mousePress(mouse.x, mouse.y, mouse.button, mouse.modifiers, clicks) && mouse.button === Qt.RightButton)
                view.menuRequested(mapToItem(null, mouse.x, mouse.y));
        }
        onPositionChanged: mouse => view.mouseMove(mouse.x, mouse.y, mouse.buttons, mouse.modifiers)
        onExited: view.mouseLeft()
        onReleased: mouse => view.mouseRelease(mouse.x, mouse.y, mouse.button, mouse.modifiers)
        onWheel: wheel => view.wheel(wheel.x, wheel.y, wheel.angleDelta.x, wheel.angleDelta.y, wheel.modifiers)
    }
}

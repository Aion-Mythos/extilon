// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import QtQuick.Window
import org.extilon

// A TerminalView with its keyboard and mouse connected.
TerminalView {
    id: view

    // Width and height usually change together. This way the shell only sees
    // the final size, and redraws its prompt once.
    function fit() {
        relayout(width, height, Screen.devicePixelRatio);
    }

    focus: true
    onWidthChanged: Qt.callLater(fit)
    onHeightChanged: Qt.callLater(fit)
    Screen.onDevicePixelRatioChanged: Qt.callLater(fit)
    Component.onCompleted: start()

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

    MouseArea {
        property int clicks: 0
        property double lastPress: 0
        property point lastPlace

        anchors.fill: parent
        acceptedButtons: Qt.LeftButton | Qt.MiddleButton | Qt.RightButton
        hoverEnabled: true
        cursorShape: Qt.IBeamCursor

        onPressed: mouse => {
            const moved = Math.abs(mouse.x - lastPlace.x) + Math.abs(mouse.y - lastPlace.y);
            const quick = Date.now() - lastPress < Application.styleHints.mouseDoubleClickInterval;
            clicks = quick && moved < 6 ? clicks % 3 + 1 : 1;
            lastPress = Date.now();
            lastPlace = Qt.point(mouse.x, mouse.y);
            view.forceActiveFocus();
            view.mousePress(mouse.x, mouse.y, mouse.button, mouse.modifiers, clicks);
        }
        onPositionChanged: mouse => view.mouseMove(mouse.x, mouse.y, mouse.buttons, mouse.modifiers)
        onReleased: mouse => view.mouseRelease(mouse.x, mouse.y, mouse.button, mouse.modifiers)
        onWheel: wheel => view.wheel(wheel.x, wheel.y, wheel.angleDelta.x, wheel.angleDelta.y, wheel.modifiers)
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
import QtQuick
import org.extilon

// The name of a button, shown below it once the mouse rests there. Its parent
// is the button. It stays inside the window.
Rectangle {
    id: tip

    property alias text: label.text
    property bool shown: false

    visible: shown && waited.done
    z: 100
    y: parent ? parent.height + 4 : 0
    width: label.implicitWidth + 16
    height: label.implicitHeight + 10
    radius: 4
    color: Settings.surface
    border.width: 1
    border.color: Settings.border
    onShownChanged: {
        waited.done = false;
        if (!shown || !parent)
            return;
        // Moved to the left where the window would cut it off.
        const room = parent.Window.width - parent.mapToItem(null, 0, 0).x;
        x = Math.min(0, room - width - 4);
        waited.restart();
    }

    Timer {
        id: waited

        property bool done: false

        interval: 600
        onTriggered: done = true
    }

    Text {
        id: label

        anchors.centerIn: parent
        color: Settings.foreground
        font.pixelSize: 12
    }
}

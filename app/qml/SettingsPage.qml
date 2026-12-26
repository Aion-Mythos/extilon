// SPDX-License-Identifier: GPL-3.0-or-later
pragma ComponentBehavior: Bound

import QtQuick
import org.extilon

// The settings that most people change, each applied at once. They go into
// settings.lua, which comes after init.lua. Everything else is in init.lua.
FocusScope {
    id: page

    signal closed

    // Each setting by its key: its `value` now, and whether it was `chosen`
    // here rather than in init.lua.
    readonly property var settings: {
        const all = {};
        for (const entry of Settings.page(Settings.revision))
            all[entry.key] = entry;
        return all;
    }
    readonly property var themes: Settings.themes()
    property var fonts: []

    function value(key) {
        return settings[key]?.value;
    }

    Accessible.role: Accessible.Pane
    Accessible.name: "Settings"
    Keys.onEscapePressed: closed()
    Component.onCompleted: fonts = Settings.fonts()

    Rectangle {
        anchors.fill: parent
        color: Settings.background
    }

    // Clicks must not reach the terminal behind.
    MouseArea {
        anchors.fill: parent
    }

    Flickable {
        id: scroller

        anchors.fill: parent
        contentHeight: content.height + 96
        clip: true
        boundsBehavior: Flickable.StopAtBounds

        Column {
            id: content

            width: Math.min(720, page.width - 48)
            x: (page.width - width) / 2
            y: 40
            spacing: 28

            Row {
                width: content.width
                spacing: 12

                Text {
                    id: heading

                    text: "Settings"
                    color: Settings.foreground
                    font.pixelSize: 22
                    font.weight: Font.DemiBold
                }

                Item {
                    width: content.width - heading.width - done.width - 24
                    height: 1
                }

                Choice {
                    id: done

                    text: "Done"
                    focus: true
                    onChosen: page.closed()
                }
            }

            Group {
                title: "Theme"

                Flow {
                    width: content.width
                    spacing: 10

                    Repeater {
                        model: page.themes

                        ThemeCard {}
                    }
                }

                Reset {
                    key: "theme"
                }
            }

            Group {
                title: "Font"

                Row {
                    spacing: 12

                    Label {
                        text: "Size"
                    }

                    Stepper {
                        key: "font.size"
                        step: 0.5
                        low: 4
                        high: 96
                        shown: Number(page.value("font.size")).toFixed(1).replace(/\.0$/, "") + " pt"
                    }

                    Reset {
                        key: "font.size"
                    }
                }

                Rectangle {
                    width: content.width
                    height: 34
                    radius: 4
                    color: Settings.surface
                    border.width: filter.activeFocus ? 2 : 1
                    border.color: filter.activeFocus ? Settings.accent : Settings.border

                    TextInput {
                        id: filter

                        anchors {
                            fill: parent
                            leftMargin: 10
                            rightMargin: 10
                        }
                        verticalAlignment: TextInput.AlignVCenter
                        color: Settings.foreground
                        selectionColor: Settings.accent
                        font.pixelSize: 13
                        clip: true
                        activeFocusOnTab: true
                        Accessible.role: Accessible.EditableText
                        Accessible.name: "Find a font"
                        Keys.onReturnPressed: {
                            if (filter.text !== "")
                                Settings.chooseText("font.family", fontList.count > 0 ? fontList.itemAtIndex(0)?.name ?? filter.text : filter.text);
                        }

                        Text {
                            visible: filter.text === ""
                            anchors.verticalCenter: parent.verticalCenter
                            text: "Find a font, now " + page.value("font.family")
                            color: Settings.muted
                            font.pixelSize: 13
                        }
                    }
                }

                Rectangle {
                    width: content.width
                    height: Math.min(200, Math.max(1, fontList.contentHeight))
                    visible: page.fonts.length > 0
                    radius: 4
                    color: Settings.surface

                    ListView {
                        id: fontList

                        anchors.fill: parent
                        clip: true
                        boundsBehavior: Flickable.StopAtBounds
                        model: page.fonts.filter(name => name.toLowerCase().includes(filter.text.toLowerCase()))

                        delegate: Rectangle {
                            id: fontRow

                            required property string modelData
                            readonly property string name: modelData
                            readonly property bool current: modelData === page.value("font.family")

                            width: fontList.width
                            height: 30
                            color: fontMouse.containsMouse ? Qt.alpha(Settings.accent, 0.15) : "transparent"
                            Accessible.role: Accessible.RadioButton
                            Accessible.name: modelData
                            Accessible.checked: current

                            Text {
                                anchors {
                                    left: parent.left
                                    leftMargin: 10
                                    verticalCenter: parent.verticalCenter
                                }
                                text: fontRow.modelData
                                font.family: fontRow.modelData
                                font.pixelSize: 14
                                color: fontRow.current ? Settings.accent : Settings.foreground
                            }

                            Text {
                                anchors {
                                    right: parent.right
                                    rightMargin: 10
                                    verticalCenter: parent.verticalCenter
                                }
                                visible: fontRow.current
                                text: "✓"
                                color: Settings.accent
                                font.pixelSize: 14
                            }

                            MouseArea {
                                id: fontMouse

                                anchors.fill: parent
                                hoverEnabled: true
                                onClicked: Settings.chooseText("font.family", fontRow.modelData)
                            }
                        }
                    }
                }

                Reset {
                    key: "font.family"
                }
            }

            Group {
                title: "Cursor"

                Row {
                    spacing: 12

                    Segments {
                        key: "cursor.shape"
                        options: [["block", "Block"], ["underline", "Underline"], ["bar", "Bar"]]
                    }

                    Reset {
                        key: "cursor.shape"
                    }
                }

                Row {
                    spacing: 12

                    Switch {
                        key: "cursor.blink"
                        text: "Blinks"
                    }

                    Reset {
                        key: "cursor.blink"
                    }
                }
            }

            Group {
                title: "Window"

                Row {
                    spacing: 12

                    Label {
                        text: "Space around the text"
                    }

                    Stepper {
                        key: "padding"
                        step: 1
                        low: 0
                        high: 100
                        shown: page.value("padding") + " px"
                    }

                    Reset {
                        key: "padding"
                    }
                }

                Row {
                    spacing: 12

                    Label {
                        text: "Panes without the focus fade"
                    }

                    Stepper {
                        key: "panes.dim"
                        step: 0.05
                        low: 0
                        high: 1
                        shown: Math.round(page.value("panes.dim") * 100) + " %"
                    }

                    Reset {
                        key: "panes.dim"
                    }
                }

                Row {
                    spacing: 12

                    Label {
                        text: "History of each pane"
                    }

                    Stepper {
                        key: "scrollback"
                        step: 5000
                        low: 0
                        high: 1000000
                        shown: Number(page.value("scrollback")).toLocaleString(Qt.locale(), "f", 0) + " rows"
                    }

                    Reset {
                        key: "scrollback"
                    }
                }
            }

            Group {
                title: "System information"

                Row {
                    spacing: 12

                    Segments {
                        key: "fetch.show"
                        options: [["first-tab", "First tab"], ["every-tab", "Every tab"], ["never", "Never"]]
                    }

                    Reset {
                        key: "fetch.show"
                    }
                }

                Row {
                    spacing: 12

                    Segments {
                        key: "fetch.logo"
                        options: page.value("fetch.logo") === "file" ? [["extilon", "Logo"], ["ascii", "Text"], ["none", "None"], ["file", "From init.lua"]] : [["extilon", "Logo"], ["ascii", "Text"], ["none", "None"]]
                    }

                    Reset {
                        key: "fetch.logo"
                    }
                }
            }

            Group {
                title: "Everything else"

                Text {
                    width: content.width
                    text: "Shortcuts, layouts, programs that ask before they close, and lines of your own for the system information are set in init.lua. What you choose here goes into settings.lua, which comes after init.lua, so it counts."
                    wrapMode: Text.Wrap
                    color: Settings.muted
                    font.pixelSize: 13
                }

                Choice {
                    text: "Open init.lua"
                    onChosen: Settings.openInit()
                }
            }
        }
    }

    // --- Parts of the page ----------------------------------------------------

    component Group: Column {
        property alias title: label.text

        width: content.width
        spacing: 10

        Text {
            id: label

            color: Settings.foreground
            font.pixelSize: 15
            font.weight: Font.DemiBold
        }
    }

    component Label: Text {
        width: 220
        height: 30
        verticalAlignment: Text.AlignVCenter
        color: Settings.foreground
        font.pixelSize: 13
    }

    // Lets init.lua decide again. Only there while the page has chosen.
    component Reset: Text {
        id: reset

        required property string key

        height: 30
        verticalAlignment: Text.AlignVCenter
        visible: page.settings[key]?.chosen ?? false
        text: "Reset"
        color: resetMouse.containsMouse ? Settings.foreground : Settings.muted
        font.pixelSize: 12
        font.underline: true
        Accessible.role: Accessible.Button
        Accessible.name: "Reset to init.lua"
        Accessible.onPressAction: Settings.reset(key)

        MouseArea {
            id: resetMouse

            anchors.fill: parent
            hoverEnabled: true
            onClicked: Settings.reset(reset.key)
        }
    }

    component Segments: Row {
        id: segments

        required property string key
        // Pairs of a value and its words.
        property var options: []

        spacing: 0

        Repeater {
            model: segments.options

            Rectangle {
                id: segment

                required property var modelData
                required property int index
                readonly property bool selected: page.value(segments.key) === modelData[0]

                width: words.implicitWidth + 28
                height: 30
                color: selected ? Qt.alpha(Settings.accent, 0.3) : segmentMouse.containsMouse ? Qt.alpha(Settings.accent, 0.12) : Settings.surface
                border.width: activeFocus ? 2 : 1
                border.color: selected || activeFocus ? Settings.accent : Settings.border
                activeFocusOnTab: true
                Accessible.role: Accessible.RadioButton
                Accessible.name: modelData[1]
                Accessible.checked: selected
                Accessible.onPressAction: choose()
                Keys.onSpacePressed: choose()
                Keys.onReturnPressed: choose()

                function choose() {
                    // A logo file can only come from init.lua.
                    if (modelData[0] !== "file")
                        Settings.chooseText(segments.key, modelData[0]);
                }

                Text {
                    id: words

                    anchors.centerIn: parent
                    text: segment.modelData[1]
                    color: Settings.foreground
                    font.pixelSize: 13
                }

                MouseArea {
                    id: segmentMouse

                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: segment.choose()
                }
            }
        }
    }

    component Stepper: Row {
        id: stepper

        required property string key
        property real step: 1
        property real low: 0
        property real high: 100
        property string shown

        function change(by) {
            const now = Number(page.value(key));
            const next = Math.min(high, Math.max(low, Math.round((now + by) / step) * step));
            if (next !== now)
                Settings.chooseNumber(key, Number(next.toFixed(4)));
        }

        spacing: 0
        activeFocusOnTab: true
        Accessible.role: Accessible.SpinBox
        Accessible.name: shown
        Keys.onLeftPressed: change(-step)
        Keys.onDownPressed: change(-step)
        Keys.onRightPressed: change(step)
        Keys.onUpPressed: change(step)

        StepButton {
            text: "−"
            onChosen: stepper.change(-stepper.step)
        }

        Rectangle {
            width: 96
            height: 30
            color: Settings.surface
            border.width: stepper.activeFocus ? 2 : 1
            border.color: stepper.activeFocus ? Settings.accent : Settings.border

            Text {
                anchors.centerIn: parent
                text: stepper.shown
                color: Settings.foreground
                font.pixelSize: 13
            }
        }

        StepButton {
            text: "+"
            onChosen: stepper.change(stepper.step)
        }
    }

    component StepButton: Rectangle {
        id: stepButton

        property alias text: sign.text

        signal chosen

        width: 30
        height: 30
        color: stepMouse.containsMouse ? Qt.alpha(Settings.accent, 0.2) : Settings.surface
        border.width: 1
        border.color: Settings.border
        Accessible.role: Accessible.Button
        Accessible.name: text === "+" ? "More" : "Less"
        Accessible.onPressAction: chosen()

        Text {
            id: sign

            anchors.centerIn: parent
            color: Settings.foreground
            font.pixelSize: 15
        }

        MouseArea {
            id: stepMouse

            anchors.fill: parent
            hoverEnabled: true
            onClicked: stepButton.chosen()
            // Held down, it keeps counting.
            onPressAndHold: repeat.start()
            onReleased: repeat.stop()
            onCanceled: repeat.stop()
        }

        Timer {
            id: repeat

            interval: 80
            repeat: true
            onTriggered: stepButton.chosen()
        }
    }

    component Switch: Row {
        id: toggle

        required property string key
        property alias text: words.text
        readonly property bool on: page.value(key) === true

        spacing: 10
        activeFocusOnTab: true
        Accessible.role: Accessible.CheckBox
        Accessible.name: text
        Accessible.checked: on
        Accessible.onToggleAction: Settings.chooseFlag(key, !on)
        Keys.onSpacePressed: Settings.chooseFlag(key, !on)
        Keys.onReturnPressed: Settings.chooseFlag(key, !on)

        Rectangle {
            width: 40
            height: 22
            radius: 11
            color: toggle.on ? Settings.accent : Settings.surface
            border.width: toggle.activeFocus ? 2 : 1
            border.color: toggle.activeFocus || toggle.on ? Settings.accent : Settings.border

            Rectangle {
                x: toggle.on ? parent.width - width - 3 : 3
                y: 3
                width: 16
                height: 16
                radius: 8
                color: toggle.on ? Settings.background : Settings.muted
            }

            MouseArea {
                anchors.fill: parent
                onClicked: Settings.chooseFlag(toggle.key, !toggle.on)
            }
        }

        Text {
            id: words

            height: 22
            verticalAlignment: Text.AlignVCenter
            color: Settings.foreground
            font.pixelSize: 13
        }
    }

    component ThemeCard: Rectangle {
        id: card

        required property var modelData
        readonly property bool current: modelData.name === page.value("theme")

        width: 168
        height: 84
        radius: 6
        color: modelData.colors[0]
        border.width: current || activeFocus ? 2 : 1
        border.color: current || activeFocus ? Settings.accent : Settings.border
        activeFocusOnTab: true
        Accessible.role: Accessible.RadioButton
        Accessible.name: modelData.name
        Accessible.checked: current
        Accessible.onPressAction: Settings.chooseText("theme", modelData.name)
        Keys.onSpacePressed: Settings.chooseText("theme", modelData.name)
        Keys.onReturnPressed: Settings.chooseText("theme", modelData.name)

        Text {
            x: 12
            y: 10
            width: card.width - 24
            text: card.modelData.name
            elide: Text.ElideRight
            color: card.modelData.colors[1]
            font.pixelSize: 13
            font.weight: card.current ? Font.DemiBold : Font.Normal
        }

        Row {
            x: 12
            anchors {
                bottom: parent.bottom
                bottomMargin: 12
            }
            spacing: 4

            Repeater {
                model: card.modelData.colors.slice(2)

                Rectangle {
                    required property string modelData

                    width: 14
                    height: 14
                    radius: 3
                    color: modelData
                }
            }
        }

        MouseArea {
            anchors.fill: parent
            onClicked: Settings.chooseText("theme", card.modelData.name)
        }
    }
}

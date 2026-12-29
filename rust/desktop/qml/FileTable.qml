pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Controls.Basic as Basic
import TwinSCP

Rectangle {
    id: root
    required property FileModel files
    required property bool remote
    required property int options
    required property var commands
    property bool ready: false
    property string prefix
    readonly property alias count: list.count
    readonly property alias menuOpen: menu.visible
    signal focused()
    signal switchSide()
    signal up()
    signal activated(bool doubleClick)
    signal operate(int key)

    Component.onCompleted: { ready = true; arrange(); }
    onOptionsChanged: if (ready) arrange()

    function focusList(): void { list.forceActiveFocus(); }

    function arrange(): void {
        const y = list.contentY - list.originY;
        files.arrange(header.column, header.descending, options);
        restore(y);
    }

    function restore(y: real): void {
        list.forceLayout();
        list.contentY = list.originY + Math.max(0, Math.min(y, list.contentHeight - list.height));
    }

    function scrollOffset(): real { return list.contentY - list.originY; }
    function scrollToStart(): void { list.positionViewAtBeginning(); }

    function choose(row: int, modifiers: int, keyboard: bool): void {
        const ctrl = !!(modifiers & Qt.ControlModifier);
        const shift = !!(modifiers & Qt.ShiftModifier);
        files.choose(row, ctrl, shift, keyboard && ctrl && !shift);
        if (keyboard && row >= 0)
            list.positionViewAtIndex(row, ListView.Contain);
    }

    function keyPress(event: var): void {
        const current = files.position;
        const page = Math.max(1, Math.floor(list.height / list.lineHeight));
        let next = current;
        event.accepted = true;
        if (event.key === Qt.Key_A && (event.modifiers & Qt.ControlModifier)) {
            files.selectAll();
            return;
        }
        switch (event.key) {
        case Qt.Key_Tab:
        case Qt.Key_Backtab:
            if (event.modifiers & Qt.ControlModifier)
                event.accepted = false;
            else
                switchSide();
            return;
        case Qt.Key_Backspace: up(); return;
        case Qt.Key_Delete: operate(8); return;
        case Qt.Key_Enter:
        case Qt.Key_Return: activated(false); return;
        case Qt.Key_Space:
        case Qt.Key_Insert: files.choose(current, true, false, false); return;
        case Qt.Key_Down: next++; break;
        case Qt.Key_Up: next--; break;
        case Qt.Key_Home: next = 0; break;
        case Qt.Key_End: next = list.count - 1; break;
        case Qt.Key_PageUp: next -= page; break;
        case Qt.Key_PageDown: next += page; break;
        case Qt.Key_Menu: menu.popup(); return;
        default:
            if (event.text && !(event.modifiers & (Qt.ControlModifier | Qt.AltModifier))) {
                prefix += event.text;
                clearPrefix.restart();
                const match = files.search(prefix);
                if (match >= 0)
                    choose(match, 0, true);
            } else {
                event.accepted = false;
            }
            return;
        }
        choose(Math.min(list.count - 1, Math.max(0, next)), event.modifiers, true);
    }

    color: list.palette.base
    border.color: list.activeFocus ? list.palette.highlight : list.palette.midlight
    radius: 3
    clip: true
    Timer { id: clearPrefix; interval: 900; onTriggered: root.prefix = "" }

    Flickable {
        id: viewport
        anchors.fill: parent
        anchors.margins: 1
        boundsBehavior: Flickable.StopAtBounds
        flickableDirection: Flickable.HorizontalFlick
        contentWidth: Math.max(width, 100 + header.sizeWidth + header.dateWidth + (root.remote ? header.modeWidth : 0))
        contentHeight: height
        clip: true
        ScrollBar.horizontal: ScrollBar {}
        FileHeader {
            id: header
            width: viewport.width
            remote: root.remote
            bytes: !!(root.options & 8)
            onSortRequested: { root.focusList(); root.arrange(); }
        }
        ListView {
            id: list
            objectName: root.remote ? "remoteFiles" : "localFiles"
            readonly property int lineHeight: Math.max(20, metrics.height + 4)
            width: viewport.contentWidth
            y: header.height
            height: viewport.height - y - (viewport.contentWidth > viewport.width ? 12 : 0)
            clip: true
            boundsBehavior: Flickable.StopAtBounds
            keyNavigationEnabled: false
            activeFocusOnTab: true
            model: root.files
            currentIndex: root.files.position
            reuseItems: true
            ScrollBar.vertical: ScrollBar {}
            Keys.onPressed: event => root.keyPress(event)
            onActiveFocusChanged: if (activeFocus) root.focused()
            FontMetrics { id: metrics }

            delegate: Rectangle {
                id: row
                required property int index
                required property string fileName
                required property string fileSize
                required property string modified
                required property string rights
                required property bool directory
                readonly property bool selected: root.files.version >= 0 && root.files.marked(index)
                readonly property color ink: selected ? list.palette.highlightedText : list.palette.text

                width: list.width
                height: list.lineHeight
                color: selected ? list.palette.highlight : index % 2 ? Qt.tint(list.palette.base, Qt.alpha(list.palette.text, 0.035)) : list.palette.base
                border.width: list.activeFocus && index === root.files.position ? 1 : 0
                border.color: selected ? list.palette.highlightedText : list.palette.highlight
                Accessible.role: Accessible.ListItem
                Accessible.name: fileName
                Accessible.selected: selected

                Row {
                    anchors.fill: parent
                    Item {
                        width: header.nameWidth
                        height: row.height
                        Rectangle {
                            anchors.verticalCenter: parent.verticalCenter
                            x: 4
                            width: row.directory ? 15 : 11
                            height: row.directory ? 11 : 14
                            radius: 1
                            border.color: row.directory ? "#d69d2c" : "#b7bcc1"
                            gradient: Gradient {
                                GradientStop { position: 0; color: row.directory ? "#ffe590" : "#ffffff" }
                                GradientStop { position: 1; color: row.directory ? "#ffbe32" : "#e6ebef" }
                            }
                            Rectangle {
                                visible: row.directory
                                width: 7
                                height: 2
                                y: -1
                                color: "#e5aa28"
                            }
                        }
                        Label {
                            anchors.fill: parent
                            anchors.leftMargin: 25
                            anchors.rightMargin: 4
                            text: row.fileName
                            textFormat: Text.PlainText
                            elide: Text.ElideMiddle
                            color: row.ink
                            verticalAlignment: Text.AlignVCenter
                        }
                    }
                    Label {
                        width: header.sizeWidth
                        height: row.height
                        text: row.fileSize
                        color: row.ink
                        rightPadding: 5
                        elide: Text.ElideLeft
                        horizontalAlignment: Text.AlignRight
                        verticalAlignment: Text.AlignVCenter
                    }
                    Label {
                        width: header.dateWidth
                        height: row.height
                        leftPadding: 4
                        text: row.modified
                        color: row.ink
                        elide: Text.ElideRight
                        verticalAlignment: Text.AlignVCenter
                    }
                    Label {
                        visible: root.remote
                        width: header.modeWidth
                        height: row.height
                        leftPadding: 4
                        text: row.rights
                        color: row.ink
                        font.family: Qt.platform.os === "windows" ? "Consolas" : "monospace"
                        verticalAlignment: Text.AlignVCenter
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    acceptedButtons: Qt.LeftButton | Qt.RightButton
                    preventStealing: true
                    onPressed: mouse => {
                        root.focusList();
                        if (mouse.button === Qt.RightButton && row.selected)
                            root.files.choose(row.index, false, false, true);
                        else
                            root.choose(row.index, mouse.modifiers, false);
                    }
                    onPositionChanged: mouse => {
                        if (!(pressedButtons & Qt.LeftButton))
                            return;
                        const next = Math.max(0, Math.min(list.count - 1, row.index + Math.floor(mouse.y / row.height)));
                        if (next !== root.files.position)
                            root.choose(next, Qt.ShiftModifier, true);
                    }
                    onClicked: mouse => { if (mouse.button === Qt.RightButton) menu.popup(); }
                    onDoubleClicked: mouse => { if (mouse.button === Qt.LeftButton) root.activated(true); }
                }
            }
            footer: MouseArea {
                width: list.width
                height: Math.max(0, list.height - list.count * list.lineHeight)
                acceptedButtons: Qt.LeftButton | Qt.RightButton
                onClicked: mouse => {
                    root.focusList();
                    if (mouse.button === Qt.RightButton)
                        menu.popup();
                }
            }
        }
    }
    Basic.Menu {
        id: menu
        property var selection: ({})
        width: 300
        onAboutToShow: selection = JSON.parse(root.files.snapshot())
        Repeater {
            model: root.remote ? 7 : 6
            delegate: Basic.MenuItem {
                required property int index
                readonly property int key: index + 3
                text: (key === 9 ? qsTr("Свойства / Права (Chmod)") : root.commands[index]) + "\tF" + key
                enabled: key <= 4 ? !!menu.selection.regular : key !== 9 || !!menu.selection.chmod
                onTriggered: root.operate(key)
            }
        }
    }
}

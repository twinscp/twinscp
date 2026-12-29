pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

ColumnLayout {
    id: root
    property var rows: []
    property var collapsed: []
    property string sid
    property string directory
    property alias search: filter.text
    signal selected(string id, string folder, bool login)
    signal newSession()
    signal folderRequested(bool rename)
    signal importRequested()
    signal settingsRequested()

    function visibleRows(): var {
        const query = filter.text.toLowerCase();
        const matches = [];
        const parents = [];
        let skip = -1;
        for (const row of rows) {
            if (skip >= 0 && row.depth > skip)
                continue;
            skip = -1;
            parents.length = row.depth;
            if (!query || row.name.toLowerCase().includes(query)) {
                for (const p of parents) {
                    if (p && !p.shown) {
                        matches.push(p.item);
                        p.shown = true;
                    }
                }
                matches.push(row);
            }
            if (!row.id) {
                parents.push({item: row, shown: matches[matches.length - 1] === row});
                if (collapsed.includes(row.folder))
                    skip = row.depth;
            }
        }
        return matches;
    }

    function toggle(folder: string): void {
        collapsed = collapsed.includes(folder) ? collapsed.filter(f => f !== folder) : collapsed.concat([folder]);
        sync();
    }

    function sync(): void {
        list.currentIndex = list.model.findIndex(r => sid ? r.id === sid : !r.id && r.folder === directory);
        if (list.currentIndex >= 0)
            list.positionViewAtIndex(list.currentIndex, ListView.Contain);
    }

    function move(step: int): void {
        const i = Math.max(0, Math.min(list.count - 1, list.currentIndex + step));
        if (list.count && i !== list.currentIndex) {
            const row = list.model[i];
            selected(row.id, row.folder, false);
        }
    }

    spacing: 7
    FormField {
        id: filter
        objectName: "search"
        placeholderText: qsTr("Поиск по имени")
        focus: true
        rightPadding: 28
        onTextChanged: {
            root.collapsed = [];
            Qt.callLater(root.sync);
        }
        Keys.onDownPressed: { list.forceActiveFocus(); root.move(1); }
        ToolButton {
            anchors.right: parent.right
            anchors.verticalCenter: parent.verticalCenter
            width: 26
            height: 24
            text: "×"
            visible: !!filter.text
            onClicked: filter.clear()
        }
    }
    Rectangle {
        Layout.fillHeight: true
        Layout.fillWidth: true
        color: filter.palette.base
        border.color: list.activeFocus ? filter.palette.highlight : filter.palette.midlight
        radius: 3
        ListView {
            id: list
            objectName: "tree"
            anchors.fill: parent
            anchors.margins: 2
            clip: true
            model: root.visibleRows()
            keyNavigationEnabled: false
            boundsBehavior: Flickable.StopAtBounds
            ScrollBar.vertical: ScrollBar {}
            Keys.onUpPressed: root.move(-1)
            Keys.onDownPressed: root.move(1)
            Keys.onLeftPressed: {
                if (!root.sid && root.directory && !root.collapsed.includes(root.directory))
                    root.toggle(root.directory);
            }
            Keys.onRightPressed: {
                if (!root.sid && root.collapsed.includes(root.directory))
                    root.toggle(root.directory);
            }
            delegate: Rectangle {
                id: entry
                required property var modelData
                required property int index
                readonly property bool folder: !modelData.id
                readonly property bool chosen: ListView.isCurrentItem
                width: list.width
                height: Math.max(21, title.implicitHeight + 4)
                color: chosen ? filter.palette.highlight : "transparent"
                Accessible.name: modelData.name
                Accessible.role: Accessible.TreeItem
                Row {
                    x: entry.modelData.depth * 28
                    height: parent.height
                    spacing: 5
                    Label {
                        width: 22
                        height: parent.height
                        horizontalAlignment: Text.AlignHCenter
                        verticalAlignment: Text.AlignVCenter
                        text: !entry.folder ? "" : root.collapsed.includes(entry.modelData.folder) ? "›" : "⌄"
                        color: title.color
                    }
                    Item {
                        width: 16
                        height: parent.height
                        Rectangle {
                            x: entry.folder ? 1 : 6
                            y: entry.folder ? parent.height / 2 - 7 : parent.height / 2 + 4
                            width: entry.folder ? 7 : 4
                            height: 4
                            color: entry.folder ? "#e59e24" : "#59646c"
                        }
                        Rectangle {
                            anchors.centerIn: parent
                            width: 15
                            height: 11
                            radius: 1
                            gradient: Gradient {
                                GradientStop { position: 0; color: entry.folder ? "#ffdf85" : "#52bbd5" }
                                GradientStop { position: 1; color: entry.folder ? "#ffbf35" : "#14688f" }
                            }
                        }
                    }
                    Label {
                        id: title
                        text: entry.modelData.name
                        textFormat: Text.PlainText
                        color: entry.chosen ? filter.palette.highlightedText : filter.palette.text
                        elide: Text.ElideRight
                        width: Math.max(0, entry.width - parent.x - 56)
                        height: parent.height
                        verticalAlignment: Text.AlignVCenter
                    }
                }
                MouseArea {
                    anchors.fill: parent
                    onClicked: mouse => {
                        list.forceActiveFocus();
                        if (entry.folder && mouse.x < entry.modelData.depth * 28 + 26)
                            root.toggle(entry.modelData.folder);
                        else if (!entry.chosen)
                            root.selected(entry.modelData.id, entry.modelData.folder, false);
                    }
                    onDoubleClicked: {
                        if (entry.folder)
                            root.toggle(entry.modelData.folder);
                        else
                            root.selected(entry.modelData.id, entry.modelData.folder, true);
                    }
                }
            }
        }
    }
    RowLayout {
        Layout.fillWidth: true
        uniformCellSizes: true
        Button {
            text: qsTr("+ Сессия")
            objectName: "newSession"
            Layout.fillWidth: true
            Layout.preferredHeight: 25
            onClicked: root.newSession()
        }
        Button {
            text: qsTr("+ Папка")
            objectName: "newFolder"
            Layout.fillWidth: true
            Layout.preferredHeight: 25
            onClicked: root.folderRequested(false)
        }
        Button {
            text: qsTr("Переименовать")
            leftPadding: 3
            rightPadding: 3
            enabled: !root.sid && !!root.directory
            Layout.fillWidth: true
            Layout.preferredHeight: 25
            onClicked: root.folderRequested(true)
        }
    }
    Button {
        objectName: "import"
        text: qsTr("Импорт из WinSCP.ini…")
        Layout.fillWidth: true
        Layout.preferredHeight: 25
        onClicked: root.importRequested()
    }
    Button {
        objectName: "settings"
        text: qsTr("Настройки приложения…")
        Layout.fillWidth: true
        Layout.preferredHeight: 25
        onClicked: root.settingsRequested()
    }
}

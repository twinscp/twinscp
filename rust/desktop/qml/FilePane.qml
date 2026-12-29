import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import TwinSCP

ColumnLayout {
    id: root
    required property bool remote
    required property string protocol
    required property int options
    required property bool viewOnDoubleClick
    required property var commands
    property int revision: 0
    property string folder
    property string error
    property alias path: address.text
    readonly property alias model: files
    readonly property alias menuOpen: table.menuOpen
    signal focused()
    signal switchSide()
    signal request(var data)
    signal operate(int key)

    function focusFiles(): void { table.focusList(); }
    function selection(): var { return JSON.parse(files.snapshot()); }

    function receive(event: var, rows: var): void {
        if (event.op === "listing") {
            if (!files.listing(rows, event.parent)) {
                error = qsTr("Ошибка чтения списка файлов");
                return;
            }
            error = "";
            revision = event.revision;
            address.text = folder = event.path;
            table.scrollToStart();
        } else if (event.op === "patch" && revision === event.revision) {
            const y = table.scrollOffset();
            files.patch(event.index, rows);
            table.restore(y);
        } else if (event.op === "failed") {
            error = event.message;
            if (event.path)
                address.text = event.path;
        }
    }

    function navigate(kind: string): void {
        request({op: "navigate", kind: kind, revision: revision, remote: remote,
                 text: address.text, index: kind === "child" ? selection().current : null});
    }

    function activate(doubleClick: bool): void {
        const kind = files.kind(files.position);
        if (kind === 1)
            navigate("up");
        else if (kind === 2)
            navigate("child");
        else if (kind === 3 && doubleClick)
            operate(viewOnDoubleClick ? 3 : 4);
    }

    spacing: 7
    FileModel { id: files }

    RowLayout {
        Layout.fillWidth: true
        spacing: 7
        Label {
            text: root.remote ? root.protocol : qsTr("Локально")
            textFormat: Text.PlainText
        }
        FormField {
            id: address
            objectName: root.remote ? "remoteAddress" : "localAddress"
            Layout.preferredWidth: 140
            Layout.minimumWidth: 50
            Accessible.name: root.remote ? qsTr("Удалённый каталог") : qsTr("Локальный каталог")
            onActiveFocusChanged: if (activeFocus) root.focused()
            onAccepted: root.navigate("address")
            Keys.onEscapePressed: { text = root.folder; root.focusFiles(); }
        }
        Button {
            text: ".."
            Accessible.name: qsTr("Вверх")
            Layout.preferredWidth: 80
            Layout.minimumWidth: 32
            Layout.preferredHeight: 25
            onClicked: { root.focusFiles(); root.navigate("up"); }
        }
        Button {
            text: qsTr("Обновить")
            Layout.preferredWidth: 82
            Layout.preferredHeight: 25
            leftPadding: 5
            rightPadding: 5
            onClicked: { root.focusFiles(); root.navigate("refresh"); }
        }
    }
    FileTable {
        id: table
        files: root.model
        remote: root.remote
        commands: root.commands
        options: root.options
        Layout.fillWidth: true
        Layout.fillHeight: true
        onFocused: root.focused()
        onSwitchSide: root.switchSide()
        onUp: root.navigate("up")
        onActivated: doubleClick => root.activate(doubleClick)
        onOperate: key => root.operate(key)
    }
    Label {
        text: root.error || (root.revision ? files.summary : qsTr("Загрузка…"))
        textFormat: Text.PlainText
    }
}

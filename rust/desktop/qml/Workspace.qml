pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import TwinSCP

ApplicationWindow {
    id: root
    property bool connectHost: true
    property bool blocked: false
    property bool shuttingDown: false
    property bool finished: false
    property bool showHidden: false
    property var prefs: ({})
    property int current: -1
    property SessionPanels page: null
    readonly property int count: records.count
    readonly property bool canAct: !blocked && !shuttingDown && !prompt.visible && !notice.visible && !(page && page.menuOpen)
    readonly property var commands: [qsTr("Просмотр"), qsTr("Редактировать"), qsTr("Копировать"),
                                     qsTr("Переместить / переименовать"), qsTr("Создать папку"),
                                     qsTr("Удалить"), qsTr("Права")]
    readonly property int flags: (showHidden ? 1 : 0) | (prefs.natural ? 2 : 0)
                                 | (prefs.foldersByName ? 4 : 0) | (prefs.bytes ? 8 : 0)
    signal request(var data)

    function indexOf(tab: int): int {
        for (let i = 0; i < records.count; ++i) {
            if (records.get(i).tab === tab)
                return i;
        }
        return -1;
    }

    function sync(): void {
        current = indexOf(controller.active);
        page = current < 0 ? null : pages.itemAt(current);
        if (page && !blocked)
            page.focusActive();
    }

    function select(tab: int): void {
        controller.select(tab);
        sync();
    }

    function cycle(backward: bool): void {
        controller.cycle(backward);
        sync();
    }

    function move(from: int, to: int): void {
        if (controller.relocate(records.get(from).tab, to)) {
            records.move(from, to, 1);
            sync();
        }
    }

    function closeTab(tab: int): void {
        const i = indexOf(tab);
        if (i < 0 || !canAct)
            return;
        controller.forget(tab);
        records.remove(i);
        sync();
        request({op: "close", tab: tab});
    }

    function receive(event: var, rows: var): void {
        switch (event.op) {
        case "open":
            if (controller.open(event.tab)) {
                records.append({tab: event.tab, title: event.name, protocol: event.protocol, tooltip: event.tooltip});
                sync();
                page.local.path = event.localPath;
                page.server.path = event.remotePath;
            }
            break;
        case "modal":
            blocked = event.blocked;
            if (!blocked) {
                raise();
                requestActivate();
                sync();
            }
            break;
        case "settings":
            if (prefs.hidden !== event.hidden)
                showHidden = event.hidden;
            prefs = event;
            if (connectHost)
                controller.expire(event.retentionDays);
            break;
        case "uploaded": bar.showUpload(event.message); break;
        case "notice":
            notices.append({caption: event.title, message: event.message});
            if (notices.count === 1)
                notice.present();
            break;
        case "bye":
            finished = true;
            if (!notices.count)
                close();
            break;
        default: {
            const i = indexOf(event.tab);
            if (i >= 0)
                pages.itemAt(i).receive(event, rows);
        }
        }
    }

    title: "TwinSCP"
    width: Math.min(1240, Screen.desktopAvailableWidth - 16)
    height: Math.min(740, Screen.desktopAvailableHeight - 55)
    minimumWidth: Math.min(855, Screen.desktopAvailableWidth - 16)
    minimumHeight: Math.min(360, Screen.desktopAvailableHeight - 55)
    visible: true
    font.pointSize: metrics.font.pointSize
    FontMetrics { id: metrics }

    WorkspaceModel {
        id: controller
        onArrived: (header, rows) => root.receive(JSON.parse(header), rows)
        onDisconnected: { root.finished = true; root.close(); }
    }
    Timer {
        interval: 3600000
        repeat: true
        running: root.connectHost && root.prefs.retentionDays !== undefined
        onTriggered: controller.expire(root.prefs.retentionDays)
    }
    ListModel { id: records }
    Component.onCompleted: {
        if (connectHost) {
            if (controller.start())
                request({op: "ready"});
            else
                Qt.exit(1);
        }
    }
    onRequest: data => {
        if (connectHost && !controller.send(JSON.stringify(data)))
            Qt.exit(1);
    }
    onClosing: event => {
        event.accepted = finished && !notices.count;
        if (notices.count)
            return;
        if (!finished && !shuttingDown && !blocked && !prompt.visible) {
            shuttingDown = true;
            request({op: "exit", order: JSON.parse(controller.shutdown())});
        }
    }

    Shortcut { sequence: "Ctrl+N"; enabled: root.canAct; onActivated: root.request({op: "manager"}) }
    Shortcut { sequence: "Ctrl+,"; enabled: root.canAct; onActivated: root.request({op: "settings"}) }
    Shortcut { sequence: "Ctrl+H"; enabled: root.canAct; onActivated: root.showHidden = !root.showHidden }
    Shortcut { sequence: "Ctrl+W"; enabled: root.canAct; onActivated: root.closeTab(controller.active) }
    Shortcut { sequence: "Ctrl+Tab"; enabled: root.canAct; onActivated: root.cycle(false) }
    Shortcut { sequence: "Ctrl+Shift+Tab"; enabled: root.canAct; onActivated: root.cycle(true) }
    Shortcut { sequence: "Alt+F4"; enabled: root.canAct; onActivated: root.close() }
    Instantiator {
        model: 7
        delegate: Shortcut {
            required property int index
            sequence: "F" + (index + 3)
            enabled: root.canAct && !!root.page
            onActivated: root.page.action(index + 3)
        }
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 10
        anchors.bottomMargin: 4
        spacing: 6
        enabled: !root.blocked && !root.shuttingDown
        SessionStrip {
            Layout.fillWidth: true
            Layout.fillHeight: false
            Layout.preferredHeight: 25
            sessions: records
            current: root.current
            onSelect: tab => root.select(tab)
            onCloseTab: tab => root.closeTab(tab)
            onMove: (from, to) => root.move(from, to)
            onNewSession: root.request({op: "manager"})
            onSettings: root.request({op: "settings"})
        }
        Item {
            Layout.fillWidth: true
            Layout.fillHeight: true
            Layout.leftMargin: 4
            Layout.rightMargin: 4
            Repeater {
                id: pages
                model: records
                delegate: SessionPanels {
                    anchors.fill: parent
                    visible: tab === controller.active
                    prefs: root.prefs
                    options: root.flags
                    swapped: !!root.prefs.swap
                    commands: root.commands
                    viewOnDoubleClick: !!root.prefs.view
                    onRequest: data => root.request(data)
                    onPrompt: (data, folder) => prompt.ask(data, folder, root.commands[data.key - 3])
                }
            }
        }
        CommandBar {
            id: bar
            Layout.fillWidth: true
            Layout.fillHeight: false
            page: root.page
            commands: root.commands
            closing: root.shuttingDown
            onOperate: key => { if (root.page) root.page.action(key); }
            onUpload: root.request({op: "upload", tab: controller.active})
            onExitRequested: root.close()
        }
    }
    // A shutdown acknowledgement may arrive before the user has read
    // the recovery paths. Keep the workspace alive until the last notice.
    ListModel { id: notices }
    Dialog {
        id: notice
        objectName: "editorNotice"
        anchors.centerIn: parent
        modal: true
        width: Math.min(540, root.width - 30)
        standardButtons: Dialog.Ok
        function present(): void {
            title = notices.get(0).caption;
            details.text = notices.get(0).message;
            details.cursorPosition = 0;
            open();
        }
        contentItem: ScrollView {
            implicitHeight: Math.min(root.height * 0.6, details.implicitHeight)
            clip: true
            TextArea {
                id: details
                readOnly: true
                selectByMouse: true
                textFormat: TextEdit.PlainText
                wrapMode: TextEdit.Wrap
            }
        }
        onClosed: {
            notices.remove(0);
            if (notices.count)
                present();
            else if (root.finished)
                root.close();
        }
    }

    FilePrompt {
        id: prompt
        onConfirmed: data => root.request(data)
        onClosed: if (root.page) root.page.focusActive()
    }
}

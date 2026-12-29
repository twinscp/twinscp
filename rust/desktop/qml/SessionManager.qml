pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import QtQuick.Controls.Basic as Basic
import QtQuick.Layouts
import QtQuick.Dialogs as Native
import TwinSCP

ApplicationWindow {
    id: root
    property string pending
    property string route
    property var folders: []
    property string selection
    property string directory
    property bool newProfile: false
    property bool loginAfterSelect: false
    property string fileKind
    property string importPath
    property bool ready: false
    readonly property bool canAct: ready && !pending && !notice.visible && !folderDialog.visible
                                   && !deletion.visible && !paths.active && !picker.visible && !folderPicker.visible

    function submit(request: var): void {
        if (pending)
            return;
        pending = request.op;
        backend.dispatch(JSON.stringify(request));
    }

    function edit(op: string): void {
        submit({op: op, form: form.values()});
    }

    function configure(proxy: bool): void {
        submit({op: "settings", proxy: proxy, folder: form.directory,
                refresh: !selection && form.initial === JSON.stringify(form.values())});
    }

    function choose(id: string, folder: string, login: bool): void {
        if (login && pending === "select") {
            loginAfterSelect = true;
            return;
        }
        if (pending)
            return;
        if (login && id === selection) {
            edit("login");
            return;
        }
        loginAfterSelect = login;
        submit({op: "select", id: id, folder: folder});
    }

    function browse(field: string): void {
        fileKind = field;
        if (field === "local")
            folderPicker.open();
        else
            picker.open();
    }

    function receive(data: var): void {
        const op = pending;
        pending = "";
        if (data.close) {
            root.close();
            return;
        }
        if (data.rows) {
            ready = true;
            folders = data.folders;
            tree.search = "";
            tree.collapsed = [];
            tree.rows = data.rows;
        }
        if (data.route !== undefined)
            route = data.route;
        if (data.form) {
            selection = data.form.id;
            directory = newProfile || (op === "settings" && !directory) ? "" : data.form.folder;
            form.load(data.form);
            scroll.contentY = 0;
            tree.sync();
            if (newProfile)
                form.focusName();
        }
        newProfile = false;
        if (op === "settings" || op === "probe") {
            root.raise();
            root.requestActivate();
        }
        if (data.message || data.error) {
            notice.title = data.error ? qsTr("Ошибка") : qsTr("TwinSCP");
            message.text = data.error || data.message;
            notice.open();
        } else if (loginAfterSelect && op === "select") {
            edit("login");
        }
        loginAfterSelect = false;
    }

    title: qsTr("TwinSCP — Менеджер сессий")
    width: Math.min(970, Screen.desktopAvailableWidth - 24)
    height: Math.min(630, Screen.desktopAvailableHeight - 70)
    minimumWidth: Math.min(895, Screen.desktopAvailableWidth - 24)
    minimumHeight: Math.min(405, Screen.desktopAvailableHeight - 70)
    visible: true
    font.pointSize: metrics.font.pointSize
    FontMetrics { id: metrics }

    ManagerModel {
        id: backend
        onCompleted: result => root.receive(JSON.parse(result))
    }
    Component.onCompleted: submit({op: "start"})
    onClosing: event => { event.accepted = !pending || pending === "probe"; }
    onActiveFocusItemChanged: {
        const item = activeFocusItem;
        if (!item || !ready)
            return;
        let ancestor = item.parent;
        while (ancestor && ancestor !== form)
            ancestor = ancestor.parent;
        if (!ancestor)
            return;
        const y = item.mapToItem(form, 0, 0).y;
        if (y < scroll.contentY)
            scroll.contentY = Math.max(0, y - 4);
        else if (y + item.height > scroll.contentY + scroll.height)
            scroll.contentY = Math.max(0, y + item.height - scroll.height + 4);
    }

    Shortcut { sequence: "Ctrl+,"; enabled: root.canAct; onActivated: root.configure(false) }
    Shortcut { sequence: "Escape"; enabled: root.canAct; onActivated: root.close() }
    Shortcut { sequences: ["Return", "Enter"]; enabled: root.canAct; onActivated: root.edit("login") }

    RowLayout {
        anchors.fill: parent
        anchors.margins: 11
        spacing: 18
        enabled: root.ready && (!root.pending || root.pending === "select")
        SessionTree {
            id: tree
            Layout.fillHeight: true
            Layout.fillWidth: false
            Layout.preferredWidth: Math.max(302, (root.width - 40) / 3)
            sid: root.selection
            directory: root.directory
            onSelected: (id, folder, login) => root.choose(id, folder, login)
            onSettingsRequested: root.configure(false)
            onNewSession: {
                root.newProfile = true;
                root.choose("", form.directory, false);
            }
            onFolderRequested: rename => {
                folderDialog.rename = rename;
                folderName.text = rename ? root.directory.split("/").pop() : "";
                folderDialog.open();
                folderName.forceActiveFocus();
                folderName.selectAll();
            }
            onImportRequested: root.browse("import")
        }
        ColumnLayout {
            Layout.fillHeight: true
            Layout.fillWidth: true
            spacing: 7

            Flickable {
                id: scroll
                Layout.fillWidth: true
                Layout.fillHeight: true
                clip: true
                boundsBehavior: Flickable.StopAtBounds
                contentHeight: form.implicitHeight
                contentWidth: width
                ScrollBar.vertical: ScrollBar {}
                SessionForm {
                    id: form
                    objectName: "form"
                    width: scroll.width - (scroll.contentHeight > scroll.height ? 16 : 6)
                    folders: root.folders
                    route: root.route
                    probing: root.pending === "probe"
                    onBrowse: field => root.browse(field)
                    onProxyRequested: root.configure(true)
                    onProbeRequested: root.edit("probe")
                }
            }
            RowLayout {
                Layout.fillWidth: true
                spacing: 7
                Button {
                    text: qsTr("Удалить")
                    objectName: "delete"
                    enabled: !!root.selection || !!root.directory
                    Layout.preferredHeight: 25
                    onClicked: deletion.open()
                }
                Button {
                    text: qsTr("Клонировать")
                    objectName: "clone"
                    enabled: !!root.selection
                    Layout.preferredHeight: 25
                    onClicked: root.submit({op: "clone", id: root.selection})
                }
                Button {
                    text: qsTr("Сохранить")
                    objectName: "save"
                    Layout.preferredHeight: 25
                    onClicked: root.edit("save")
                }
                Item { Layout.fillWidth: true }
                Button {
                    text: qsTr("Войти")
                    objectName: "login"
                    Layout.preferredHeight: 25
                    Layout.minimumWidth: 80
                    onClicked: root.edit("login")
                }
            }
        }
    }

    // Fluent's effect-based dialog background disappears with the software renderer.
    Basic.Dialog {
        id: notice
        modal: true
        anchors.centerIn: parent
        width: Math.min(root.width - 60, Math.max(335, message.implicitWidth + 44))
        standardButtons: Basic.Dialog.Ok
        onClosed: if (!root.ready) root.close()
        Label { id: message; width: parent.width; textFormat: Text.PlainText; wrapMode: Text.Wrap }
    }
    Basic.Dialog {
        id: folderDialog
        property bool rename
        title: qsTr("Папка")
        modal: true
        anchors.centerIn: parent
        width: 335
        standardButtons: Basic.Dialog.Ok | Basic.Dialog.Cancel
        onAccepted: root.submit({op: "folder", folder: root.directory, name: folderName.text, rename: rename})
        ColumnLayout {
            anchors.fill: parent
            Label { text: qsTr("Название папки") }
            FormField { id: folderName; objectName: "folderName"; onAccepted: folderDialog.accept() }
        }
    }
    Basic.Dialog {
        id: deletion
        title: qsTr("Удаление")
        modal: true
        anchors.centerIn: parent
        width: 370
        onAccepted: root.submit({op: "delete", id: root.selection, folder: root.directory})
        Label {
            width: parent.width
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: qsTr("Удалить «%1»?").arg(root.selection
                  ? tree.rows.find(r => r.id === root.selection)?.name || ""
                  : root.directory + qsTr(" со всем содержимым"))
        }
        footer: DialogButtonBox {
            Button { text: qsTr("Да"); DialogButtonBox.buttonRole: DialogButtonBox.AcceptRole }
            Button { text: qsTr("Нет"); focus: true; DialogButtonBox.buttonRole: DialogButtonBox.RejectRole }
        }
    }
    Native.FolderDialog {
        id: folderPicker
        onAccepted: form.setPath("local", backend.localPath(selectedFolder))
    }
    Native.FileDialog {
        id: picker
        title: root.fileKind === "import" ? qsTr("Импорт WinSCP")
             : root.fileKind === "ca_file" ? qsTr("Сертификат CA в формате PEM") : qsTr("Выберите ключ OpenSSH")
        nameFilters: root.fileKind === "import" ? ["WinSCP (*.ini)", qsTr("Все (*)")]
                   : root.fileKind === "ca_file" ? ["PEM (*.pem *.crt *.cer)", qsTr("Все (*)")] : [qsTr("Все (*)")]
        onAccepted: {
            const path = backend.localPath(selectedFile);
            if (root.fileKind === "import") {
                root.importPath = path;
                paths.active = true;
            } else {
                form.setPath(root.fileKind, path);
            }
        }
    }
    Loader {
        id: paths
        active: false
        sourceComponent: ImportPaths {
            embedded: true
            transientParent: root
            modality: Qt.WindowModal
            onPathsChosen: (source, target) => root.submit({op: "import", path: root.importPath,
                                                           source: source, target: target})
            onClosing: Qt.callLater(() => { paths.active = false; })
        }
    }
}

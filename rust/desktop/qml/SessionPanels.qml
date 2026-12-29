pragma ComponentBehavior: Bound
import QtQuick

Item {
    id: root
    required property int tab
    required property string protocol
    required property int options
    required property bool swapped
    required property bool viewOnDoubleClick
    required property var commands
    required property var prefs
    property bool serverActive: false
    property real fraction: 0.5
    property string message
    property bool busy: false
    property int percent: 0
    property string unsent
    readonly property alias local: localPane
    readonly property alias server: remotePane
    readonly property bool menuOpen: localPane.menuOpen || remotePane.menuOpen
    readonly property real boundary: Math.round((width - grip.width) * fraction)
    signal request(var data)
    signal prompt(var data, string folder)

    ListModel { id: previews }
    Instantiator {
        model: previews
        delegate: Viewer {
            id: viewer
            required property string token
            required property int index
            property bool retained: true
            transientParent: root.Window.window
            prefs: root.prefs
            onReleased: {
                if (retained) {
                    retained = false;
                    root.route({op: "release", token: token});
                }
            }
            onClosing: {
                released();
                Qt.callLater(function() {
                    if (viewer.index >= 0)
                        previews.remove(viewer.index);
                });
            }
        }
    }

    function focusActive(): void { (serverActive ? server : local).focusFiles(); }

    function receive(data: var, rows: var): void {
        if (data.op === "preview") {
            previews.append({original: data.path, localPath: data.local, token: data.token});
        } else if (data.op === "status") {
            message = data.message;
            busy = data.busy;
            percent = data.percent;
            unsent = data.unsent;
        } else {
            (data.remote ? server : local).receive(data, rows);
        }
    }

    function route(data: var): void {
        data.tab = tab;
        request(data);
    }

    function action(key: int): void {
        const pane = serverActive ? server : local;
        const other = serverActive ? local : server;
        const selection = pane.selection();
        const data = {op: "action", key: key, tab: tab, remote: serverActive, selection: selection,
                      revision: pane.revision, destination: other.revision};
        if (key >= 5 && key <= 8) {
            if (busy || !pane.folder)
                return;
            if (key !== 7 && !selection.selected.length) {
                message = qsTr("Выберите файл или папку");
                return;
            }
            if (key !== 5) {
                prompt(data, pane.folder);
                return;
            }
        }
        request(data);
    }

    // Keep the two models alive when swapping sides. A width change never
    // moves the selection, focus, scroll position or source of a transfer.
    FilePane {
        id: localPane
        objectName: "localPane"
        x: root.swapped ? grip.x + grip.width : 0
        width: root.swapped ? root.width - x : grip.x
        height: parent.height
        remote: false
        protocol: root.protocol
        commands: root.commands
        options: root.options
        viewOnDoubleClick: root.viewOnDoubleClick
        onFocused: root.serverActive = false
        onSwitchSide: remotePane.focusFiles()
        onRequest: data => root.route(data)
        onOperate: key => { root.serverActive = false; root.action(key); }
    }

    MouseArea {
        id: grip
        objectName: "divider"
        x: root.boundary
        width: 7
        height: parent.height
        cursorShape: Qt.SplitHCursor
        onDoubleClicked: root.fraction = 0.5
        onPositionChanged: mouse => {
            if (pressed) {
                const span = root.width - width;
                const min = Math.min(280, span / 2);
                root.fraction = Math.min(span - min, Math.max(min, x + mouse.x)) / span;
            }
        }
    }

    FilePane {
        id: remotePane
        objectName: "remotePane"
        x: root.swapped ? 0 : grip.x + grip.width
        width: root.swapped ? grip.x : root.width - x
        height: parent.height
        remote: true
        protocol: root.protocol
        commands: root.commands
        options: root.options
        viewOnDoubleClick: root.viewOnDoubleClick
        onFocused: root.serverActive = true
        onSwitchSide: localPane.focusFiles()
        onRequest: data => root.route(data)
        onOperate: key => { root.serverActive = true; root.action(key); }
    }
}

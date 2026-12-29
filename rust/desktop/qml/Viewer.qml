pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import TwinSCP

ApplicationWindow {
    id: root
    required property string original
    required property string localPath
    required property var prefs
    property bool loading: true
    property bool previous: false
    property bool more: false
    property string description: qsTr("Открытие файла…")
    property string error
    property bool imageMode: false
    readonly property bool fitDefault: prefs.fitImage !== false
    readonly property bool paged: previous || more
    signal released()

    title: original + qsTr(" — Просмотр · TwinSCP")
    width: Math.min(900, Screen.desktopAvailableWidth * 0.85)
    height: Math.min(640, Screen.desktopAvailableHeight * 0.85)
    minimumWidth: Math.min(470, Screen.desktopAvailableWidth)
    minimumHeight: 160
    visible: true

    function fail(message: string): void {
        error = message;
        loading = false;
        released();
    }

    function turn(forward: bool): void {
        loading = true;
        if (!reader.turn(forward))
            fail(qsTr("Не удалось открыть страницу"));
    }

    Component.onCompleted: {
        requestActivate();
        if (!reader.load(localPath, original))
            fail(qsTr("Не удалось открыть файл"));
    }
    onFitDefaultChanged: canvas.resetZoom()
    Shortcut { sequence: "Esc"; onActivated: root.close() }
    ViewerModel {
        id: reader
        onPage: (content, info, back, next) => {
            root.description = info;
            root.previous = back;
            root.more = next;
            textArea.text = content;
            textArea.cursorPosition = 0;
            scroll.contentItem.contentX = 0;
            scroll.contentItem.contentY = 0;
            textArea.forceActiveFocus();
            root.loading = false;
            if (!root.paged)
                root.released();
        }
        onPicture: (url, size) => {
            root.imageMode = true;
            picture.fileSize = size;
            picture.source = url;
        }
        onFailed: message => root.fail(message)
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 10
        spacing: 6
        RowLayout {
            Layout.fillWidth: true
            Label {
                objectName: "viewerInfo"
                Layout.fillWidth: true
                elide: Text.ElideRight
                textFormat: Text.PlainText
                text: root.description
            }
            Button {
                objectName: "previousPage"
                text: qsTr("Назад")
                visible: root.paged
                enabled: !root.loading && !root.error && root.previous
                onClicked: root.turn(false)
            }
            Button {
                objectName: "nextPage"
                text: qsTr("Далее")
                visible: root.paged
                enabled: !root.loading && !root.error && root.more
                onClicked: root.turn(true)
            }
            Label {
                visible: root.imageMode
                text: Math.round(canvas.zoom * 100) + "%"
            }
            Button {
                objectName: "fitImage"
                visible: root.imageMode
                text: qsTr("По размеру окна")
                onClicked: canvas.fit = true
            }
            Button {
                objectName: "actualSize"
                visible: root.imageMode
                text: "100%"
                onClicked: canvas.zoomAt(1, canvas.width / 2, canvas.height / 2)
            }
            Button { text: qsTr("Закрыть"); onClicked: root.close() }
        }

        Label {
            visible: !!root.error
            Layout.fillWidth: true
            Layout.fillHeight: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: root.error
        }
        ScrollView {
            id: scroll
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: !root.imageMode && !root.error
            clip: true
            ScrollBar.horizontal.policy: root.prefs.wrapText ? ScrollBar.AlwaysOff : ScrollBar.AsNeeded
            TextArea {
                id: textArea
                objectName: "previewText"
                readOnly: true
                selectByMouse: true
                textFormat: TextEdit.PlainText
                verticalAlignment: TextEdit.AlignTop
                Keys.onEscapePressed: root.close()
                wrapMode: root.prefs.wrapText ? TextEdit.Wrap : TextEdit.NoWrap
                readonly property font fixed: reader.font()
                font.family: fixed.family
                font.pointSize: root.prefs.fontSize || fixed.pointSize
                tabStopDistance: (root.prefs.tabWidth || 8) * metrics.advanceWidth(" ")
                FontMetrics { id: metrics; font: textArea.font }
            }
        }

        Flickable {
            id: canvas
            objectName: "previewImage"
            Layout.fillWidth: true
            Layout.fillHeight: true
            visible: root.imageMode && !root.error
            clip: true
            focus: root.imageMode
            Keys.onEscapePressed: root.close()
            boundsBehavior: Flickable.StopAtBounds
            property bool fit: root.fitDefault
            property real manual: 1
            readonly property real zoom: fit && picture.sourceSize.width > 0 && picture.sourceSize.height > 0
                                         ? Math.min(width / picture.sourceSize.width, height / picture.sourceSize.height) : manual
            contentWidth: Math.max(width, picture.width)
            contentHeight: Math.max(height, picture.height)
            ScrollBar.vertical: ScrollBar {}
            ScrollBar.horizontal: ScrollBar {}

            function resetZoom(): void {
                manual = 1;
                fit = root.fitDefault;
            }

            function zoomAt(value: real, px: real, py: real): void {
                if (zoom <= 0)
                    return;
                const x0 = (contentX + px - picture.x) / zoom;
                const y0 = (contentY + py - picture.y) / zoom;
                manual = Math.min(64, Math.max(0.001, value));
                fit = false;
                contentX = Math.max(0, Math.min(contentWidth - width, x0 * zoom + picture.x - px));
                contentY = Math.max(0, Math.min(contentHeight - height, y0 * zoom + picture.y - py));
            }

            WheelHandler {
                target: null
                acceptedDevices: PointerDevice.Mouse | PointerDevice.TouchPad
                onWheel: event => {
                    const dy = event.angleDelta.y || event.pixelDelta.y;
                    if (dy)
                        canvas.zoomAt(canvas.zoom * (dy > 0 ? 1.2 : 1 / 1.2), event.x, event.y);
                    event.accepted = true;
                }
            }

            Image {
                id: picture
                property string fileSize
                asynchronous: true
                cache: false
                autoTransform: true
                smooth: true
                width: sourceSize.width * canvas.zoom
                height: sourceSize.height * canvas.zoom
                x: (canvas.contentWidth - width) / 2
                y: (canvas.contentHeight - height) / 2
                onStatusChanged: {
                    if (status === Image.Ready) {
                        root.description = sourceSize.width + " × " + sourceSize.height + " px    ·    " + fileSize;
                        root.loading = false;
                        root.released();
                    } else if (status === Image.Error) {
                        root.fail(qsTr("Не удалось открыть изображение %1").arg(root.original));
                    }
                }
            }
        }
    }
}

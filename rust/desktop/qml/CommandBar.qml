pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

ColumnLayout {
    id: root
    required property var commands
    required property SessionPanels page
    required property bool closing
    property string notification
    signal operate(int key)
    signal upload()
    signal exitRequested()

    function showUpload(message: string): void {
        notification = message;
        notice.restart();
    }

    spacing: 9
    Timer { id: notice; interval: 2000 }

    RowLayout {
        Layout.fillWidth: true
        spacing: 6
        Repeater {
            model: root.commands
            delegate: Button {
                required property int index
                required property string modelData
                objectName: "action" + (index + 3)
                focusPolicy: Qt.NoFocus
                Layout.fillWidth: true
                Layout.preferredWidth: index === 3 ? 208 : 135
                Layout.minimumWidth: 80
                Layout.preferredHeight: 25
                leftPadding: 3
                rightPadding: 3
                text: "F" + (index + 3) + "   " + modelData
                ToolTip.visible: hovered && width < implicitWidth
                ToolTip.text: text
                onClicked: root.operate(index + 3)
            }
        }
        Button {
            text: qsTr("Alt+F4   Выход")
            focusPolicy: Qt.NoFocus
            Layout.fillWidth: true
            Layout.preferredWidth: 135
            Layout.preferredHeight: 25
            onClicked: root.exitRequested()
        }
    }

    RowLayout {
        Layout.fillWidth: true
        Layout.minimumHeight: 21
        Label {
            objectName: "status"
            Layout.fillWidth: true
            elide: Text.ElideRight
            textFormat: Text.PlainText
            text: root.closing ? qsTr("Завершение операций…") : notice.running ? root.notification
                  : !root.page ? qsTr("Ctrl+N — новая сессия") : root.page.message
            color: notice.running ? "#229954" : palette.text
        }
        Button {
            visible: !!root.page && !!root.page.unsent
            text: qsTr("Загрузить изменения")
            objectName: "upload"
            focusPolicy: Qt.NoFocus
            Layout.preferredHeight: 25
            ToolTip.visible: hovered
            ToolTip.text: root.page && root.page.unsent ? qsTr("Не отправлено файлов: %1").arg(root.page.unsent.split("\n").length)
                          + "\n" + root.page.unsent : ""
            onClicked: root.upload()
        }
        ProgressBar {
            Layout.preferredWidth: 200
            visible: !!root.page && root.page.busy
            indeterminate: !root.page || !root.page.percent
            from: 0
            to: 100
            value: root.page ? root.page.percent : 0
        }
    }
}

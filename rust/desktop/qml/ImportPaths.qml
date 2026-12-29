import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import TwinSCP

ApplicationWindow {
    id: root
    property bool embedded: false
    signal pathsChosen(string source, string target)

    function submit(): void {
        if (embedded && !!source.text === !!target.text) {
            pathsChosen(source.text, target.text);
            root.close();
        } else if (!embedded && dialog.acceptPaths(source.text, target.text)) {
            root.close();
        } else {
            errorLabel.visible = true;
        }
    }

    title: qsTr("Замена префикса пути")
    font.pointSize: systemFont.font.pointSize
    visible: true
    minimumWidth: content.implicitWidth + 24
    minimumHeight: content.implicitHeight + 24
    width: minimumWidth
    height: minimumHeight
    flags: Qt.Dialog | Qt.WindowTitleHint | Qt.WindowCloseButtonHint

    FontMetrics {
        id: systemFont
    }

    DialogModel {
        id: dialog
    }
    Shortcut {
        sequence: "Esc"
        onActivated: root.close()
    }

    ColumnLayout {
        id: content
        anchors.fill: parent
        anchors.margins: 12
        spacing: 8

        Label {
            text: qsTr("Для каталогов и ключей. Оставьте пустым для сохранения путей.")
        }
        GridLayout {
            Layout.fillWidth: true
            columns: 2
            columnSpacing: 10

            Label {
                text: qsTr("Было")
            }
            TextField {
                id: source
                objectName: "source"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(26, contentHeight + 8)
                focus: true
                Accessible.name: qsTr("Было")
                placeholderText: "C:\\Projects\\"
                onTextEdited: errorLabel.visible = false
                onAccepted: root.submit()
            }
            Label {
                text: qsTr("Стало")
            }
            TextField {
                id: target
                objectName: "target"
                Layout.fillWidth: true
                Layout.preferredHeight: Math.max(26, contentHeight + 8)
                Accessible.name: qsTr("Стало")
                placeholderText: "/home/user/projects/"
                onTextEdited: errorLabel.visible = false
                onAccepted: root.submit()
            }
        }
        Label {
            id: errorLabel
            objectName: "pathError"
            text: qsTr("Для замены заполните оба поля.")
            visible: false
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            Button {
                text: qsTr("OK")
                Layout.preferredHeight: Math.max(24, implicitContentHeight + 6)
                onClicked: root.submit()
            }
            Button {
                text: qsTr("Отмена")
                Layout.preferredHeight: Math.max(24, implicitContentHeight + 6)
                onClicked: root.close()
            }
        }
    }
}

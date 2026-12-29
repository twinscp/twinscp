import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

Dialog {
    id: root
    property var operation: ({})
    property string description
    readonly property bool removing: operation.key === 8
    signal confirmed(var data)

    function ask(data: var, folder: string, label: string): void {
        operation = data;
        const names = data.selection.preview;
        const count = data.selection.selected.length;
        title = removing ? qsTr("Удаление") : label;
        if (removing) {
            description = qsTr("Удалить из %1 без возможности восстановления?").arg(folder) + "\n"
                          + names.join("\n") + (count > 10 ? qsTr("\n… Всего: %1").arg(count) : "");
        } else {
            description = data.key === 7 ? qsTr("Имя папки") : count > 1 ? qsTr("Каталог назначения") : qsTr("Новое имя или путь");
            input.text = data.key === 6 && count === 1 ? names[0] : "";
        }
        open();
        if (removing) {
            cancel.forceActiveFocus();
        } else {
            input.forceActiveFocus();
            input.selectAll();
        }
    }

    width: Math.min(460, parent.width - 30)
    modal: true
    anchors.centerIn: parent
    onAccepted: {
        operation.confirmed = removing;
        operation.value = removing ? "" : input.text;
        confirmed(operation);
    }

    ColumnLayout {
        anchors.fill: parent
        Label {
            text: root.description
            textFormat: Text.PlainText
            wrapMode: Text.Wrap
            Layout.fillWidth: true
            maximumLineCount: 14
            elide: Text.ElideRight
        }
        FormField {
            id: input
            objectName: "operationName"
            visible: !root.removing
            onAccepted: if (text) root.accept()
        }
    }
    footer: DialogButtonBox {
        Button {
            text: root.removing ? qsTr("Да") : qsTr("OK")
            enabled: root.removing || !!input.text
            DialogButtonBox.buttonRole: DialogButtonBox.AcceptRole
        }
        Button {
            id: cancel
            text: root.removing ? qsTr("Нет") : qsTr("Отмена")
            DialogButtonBox.buttonRole: DialogButtonBox.RejectRole
        }
    }
}

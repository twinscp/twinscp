import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

RowLayout {
    id: root
    required property string title
    property alias text: field.text
    property alias remember: save.checked
    function conceal(): void { reveal.checked = false; }

    Layout.fillWidth: true
    spacing: 9
    onVisibleChanged: conceal()

    FormField {
        id: field
        objectName: root.objectName + "Input"
        echoMode: reveal.checked ? TextInput.Normal : TextInput.Password
        Accessible.name: root.title
    }
    Button {
        id: reveal
        checkable: true
        text: checked ? qsTr("Скрыть") : qsTr("Показать")
        Layout.preferredHeight: 25
    }
    CheckBox {
        id: save
        text: qsTr("Сохранить")
        ToolTip.visible: hovered
        ToolTip.text: qsTr("Сохранить в системном хранилище при сохранении сессии")
    }
}

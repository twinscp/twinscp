pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import TwinSCP

ApplicationWindow {
    id: root

    required property string filePath
    required property string initialMode

    function submit(): void {
        if (permissions.acceptMode())
            root.close();
    }

    title: qsTr("TwinSCP — Права доступа")
    font.pointSize: systemFont.font.pointSize
    visible: true
    minimumWidth: Math.max(435, content.implicitWidth + 24)
    minimumHeight: content.implicitHeight + 24
    width: minimumWidth
    height: minimumHeight
    flags: Qt.Dialog | Qt.WindowTitleHint | Qt.WindowCloseButtonHint

    FontMetrics {
        id: systemFont
    }

    DialogModel {
        id: permissions
    }

    Component.onCompleted: {
        permissions.edit(initialMode);
        input.forceActiveFocus();
        input.selectAll();
    }

    Shortcut {
        sequence: "Esc"
        onActivated: root.close()
    }

    ColumnLayout {
        id: content

        anchors.fill: parent
        anchors.margins: 12
        spacing: 14

        TextEdit {
            Layout.fillWidth: true
            Layout.preferredWidth: 400
            Layout.maximumHeight: 5 * systemFont.height
            clip: true
            text: root.filePath
            textFormat: TextEdit.PlainText
            color: root.palette.text
            selectedTextColor: root.palette.highlightedText
            selectionColor: root.palette.highlight
            selectByMouse: true
            readOnly: true
            wrapMode: TextEdit.Wrap
        }
        Label {
            Layout.fillWidth: true
            Layout.preferredWidth: 400
            text: qsTr("Сервер не сообщил текущие права. Укажите новый режим вручную.")
            visible: !root.initialMode
            wrapMode: Text.WordWrap
        }
        GridLayout {
            Layout.fillWidth: true
            columns: 4
            columnSpacing: 6
            rowSpacing: 10

            Repeater {
                model: [qsTr("Чтение (r)"), qsTr("Запись (w)"), qsTr("Выполнение (x)")]
                delegate: Label {
                    required property int index
                    required property string modelData
                    Layout.row: 0
                    Layout.column: index + 1
                    Layout.fillWidth: true
                    Layout.preferredWidth: 96
                    horizontalAlignment: Text.AlignHCenter
                    text: modelData
                }
            }
            Repeater {
                id: groups
                model: [qsTr("Владелец"), qsTr("Группа"), qsTr("Остальные")]
                delegate: Label {
                    required property int index
                    required property string modelData
                    Layout.column: 0
                    Layout.row: index + 1
                    Layout.fillWidth: true
                    Layout.preferredWidth: 96
                    text: modelData
                }
            }
            Repeater {
                model: 9
                delegate: CheckBox {
                    required property int index
                    readonly property int mask: 1 << (8 - index)
                    objectName: "bit" + index
                    Layout.row: Math.floor(index / 3) + 1
                    Layout.column: index % 3 + 1
                    Layout.alignment: Qt.AlignHCenter
                    Layout.preferredHeight: Math.max(24, implicitIndicatorHeight)
                    Accessible.name: qsTr("%1 — %2").arg(groups.model[Math.floor(index / 3)]).arg("rwx"[index % 3])
                    checked: (permissions.bits & mask) !== 0
                    onClicked: permissions.toggle(mask)
                }
            }
        }

        RowLayout {
            spacing: 10

            Label {
                text: qsTr("Режим")
            }
            TextField {
                id: input
                objectName: "octal"
                Layout.preferredWidth: 85
                Layout.preferredHeight: Math.max(26, contentHeight + 8)
                maximumLength: 4
                validator: RegularExpressionValidator {
                    regularExpression: /[0-7]{3,4}/
                }
                placeholderText: "0644"
                Accessible.name: qsTr("Режим")
                ToolTip.visible: hovered
                ToolTip.text: qsTr("Три или четыре восьмеричные цифры. Старший разряд задаёт особые биты.")
                font.family: Qt.platform.os === "windows" ? "Consolas" : "monospace"
                text: permissions.octal
                onTextEdited: permissions.edit(text)
                onAccepted: root.submit()
            }
            Label {
                objectName: "symbolic"
                font.family: input.font.family
                text: permissions.valid ? permissions.symbolic : qsTr("Три или четыре цифры от 0 до 7")
            }
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            Button {
                text: qsTr("Отмена")
                Layout.preferredHeight: Math.max(24, implicitContentHeight + 6)
                onClicked: root.close()
            }
            Button {
                objectName: "apply"
                text: qsTr("Применить")
                Layout.preferredHeight: Math.max(24, implicitContentHeight + 6)
                enabled: permissions.valid
                onClicked: root.submit()
            }
        }
    }
}

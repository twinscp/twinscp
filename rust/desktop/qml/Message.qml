pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts
import TwinSCP

ApplicationWindow {
    id: root
    required property string caption
    required property string message
    required property bool question
    title: caption
    visible: true
    flags: Qt.Dialog | Qt.WindowTitleHint | Qt.WindowCloseButtonHint
    width: Math.min(540, Screen.desktopAvailableWidth - 32)
    height: Math.min(Screen.desktopAvailableHeight - 80, Math.max(164, details.implicitHeight + 104))
    minimumWidth: Math.min(320, width)
    minimumHeight: Math.min(150, height)

    DialogModel { id: answer }
    Shortcut { sequence: "Escape"; onActivated: root.close() }
    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 16
        spacing: 14
        ScrollView {
            Layout.fillWidth: true
            Layout.fillHeight: true
            contentWidth: availableWidth
            clip: true
            TextArea {
                id: details
                readOnly: true
                selectByMouse: true
                wrapMode: TextEdit.Wrap
                textFormat: TextEdit.PlainText
                text: root.message
                background: null
            }
        }
        RowLayout {
            Layout.alignment: Qt.AlignRight
            Button {
                visible: root.question
                text: qsTr("Да")
                onClicked: {
                    answer.confirm();
                    root.close();
                }
            }
            Button {
                focus: true
                text: root.question ? qsTr("Нет") : qsTr("ОК")
                onClicked: root.close()
                Keys.onReturnPressed: root.close()
                Keys.onEnterPressed: root.close()
            }
        }
    }
}

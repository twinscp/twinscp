import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

RowLayout {
    id: root
    required property string title
    Layout.topMargin: 10
    Layout.fillWidth: true
    spacing: 8

    Label {
        id: caption
        text: root.title
        font.bold: true
    }
    Rectangle {
        Layout.fillWidth: true
        implicitHeight: 1
        color: caption.palette.mid
    }
}

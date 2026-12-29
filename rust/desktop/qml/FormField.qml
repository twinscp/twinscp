import QtQuick
import QtQuick.Controls.Basic
import QtQuick.Layouts

TextField {
    id: field
    property string browseTitle
    signal browseRequested()

    Layout.fillWidth: true
    Layout.preferredHeight: Math.max(28, contentHeight + 8)
    selectByMouse: true
    leftPadding: 8
    rightPadding: browseTitle ? 32 : 8
    background: Rectangle {
        color: field.palette.base
        border.color: field.activeFocus ? field.palette.highlight : field.palette.mid
        radius: 5
    }
    ToolButton {
        anchors.right: parent.right
        anchors.verticalCenter: parent.verticalCenter
        width: 28
        height: 26
        visible: field.browseTitle !== ""
        padding: 0
        text: "📂"
        Accessible.name: field.browseTitle
        ToolTip.text: field.browseTitle
        ToolTip.visible: hovered
        onClicked: field.browseRequested()
    }
}

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

RowLayout {
    id: root
    required property string title
    property alias expanded: toggle.checked
    Layout.fillWidth: true
    spacing: 12
    ToolButton {
        id: toggle
        text: (checked ? "⌄   " : "›   ") + root.title
        checkable: true
        Layout.preferredHeight: 27
    }
    Rectangle {
        Layout.fillWidth: true
        implicitHeight: 1
        color: toggle.palette.mid
    }
}

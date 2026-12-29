import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

Flickable {
    id: root
    required property string heading
    required property string description
    default property alias fields: column.data
    clip: true
    boundsBehavior: Flickable.StopAtBounds
    contentWidth: width
    contentHeight: column.implicitHeight + 14
    ScrollBar.vertical: ScrollBar {}

    FontMetrics { id: metrics }
    ColumnLayout {
        id: column
        x: 2
        y: 6
        width: Math.max(0, root.width - 16)
        spacing: 8
        Label {
            text: root.heading
            font.bold: true
            font.pointSize: metrics.font.pointSize + 4
        }
        Label {
            text: root.description
            Layout.fillWidth: true
            wrapMode: Text.Wrap
        }
    }
}

pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls

Item {
    id: root
    required property bool remote
    required property bool bytes
    property int column: 0
    property bool descending: false
    property real sizeWidth: bytes ? 128 : 84
    property real dateWidth: 145
    property real modeWidth: 99
    readonly property real nameWidth: Math.max(100, width - sizeWidth - dateWidth - (remote ? modeWidth : 0))
    readonly property var widths: [nameWidth, sizeWidth, dateWidth, modeWidth]
    signal sortRequested()
    implicitHeight: 24
    onBytesChanged: sizeWidth = bytes ? 128 : 84

    Row {
        anchors.fill: parent
        Repeater {
            model: root.remote ? 4 : 3
            delegate: Rectangle {
                id: cell
                required property int index
                width: root.widths[index]
                height: root.height
                color: sort.containsMouse ? caption.palette.alternateBase : caption.palette.base
                Label {
                    id: caption
                    anchors.fill: parent
                    anchors.leftMargin: 5
                    verticalAlignment: Text.AlignVCenter
                    text: [qsTr("Имя"), qsTr("Размер"), qsTr("Изменён"), qsTr("Права")][cell.index]
                    elide: Text.ElideRight
                }
                Label {
                    anchors.horizontalCenter: parent.horizontalCenter
                    anchors.top: parent.top
                    visible: root.column === cell.index
                    text: root.descending ? "⌄" : "⌃"
                    color: palette.highlight
                    font.pixelSize: 10
                }
                MouseArea {
                    id: sort
                    objectName: "sort" + cell.index
                    anchors.fill: parent
                    hoverEnabled: true
                    onClicked: {
                        root.descending = root.column === cell.index && !root.descending;
                        root.column = cell.index;
                        root.sortRequested();
                    }
                }
                Rectangle {
                    anchors.left: parent.left
                    visible: cell.index > 0
                    height: parent.height
                    width: 1
                    color: caption.palette.midlight
                    MouseArea {
                        anchors.centerIn: parent
                        width: 8
                        height: parent.height
                        cursorShape: Qt.SplitHCursor
                        property real origin
                        property real original
                        onPressed: mouse => {
                            origin = mapToItem(root, mouse.x, 0).x;
                            original = root.widths[cell.index];
                        }
                        onPositionChanged: mouse => {
                            if (!pressed)
                                return;
                            const next = Math.min(360, Math.max(56, original + origin - mapToItem(root, mouse.x, 0).x));
                            if (cell.index === 1)
                                root.sizeWidth = next;
                            else if (cell.index === 2)
                                root.dateWidth = next;
                            else
                                root.modeWidth = next;
                        }
                    }
                }
            }
        }
    }
}

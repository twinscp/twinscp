pragma ComponentBehavior: Bound
import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

RowLayout {
    id: root
    required property ListModel sessions
    required property int current
    signal select(int tab)
    signal move(int from, int to)
    signal closeTab(int tab)
    signal newSession()
    signal settings()

    spacing: 7

    Rectangle {
        Layout.fillWidth: true
        Layout.fillHeight: true
        radius: 3
        color: tabs.palette.base
        ListView {
            id: tabs
            objectName: "sessionTabs"
            anchors.fill: parent
            orientation: ListView.Horizontal
            model: root.sessions
            currentIndex: root.current
            boundsBehavior: Flickable.StopAtBounds
            clip: true
            interactive: false
            onCurrentIndexChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)
            onWidthChanged: if (currentIndex >= 0) positionViewAtIndex(currentIndex, ListView.Contain)
            WheelHandler {
                onWheel: event => {
                    const max = Math.max(0, tabs.contentWidth - tabs.width);
                    tabs.contentX = Math.max(0, Math.min(max, tabs.contentX - event.angleDelta.y));
                }
            }
            delegate: Rectangle {
                id: button
                required property int index
                required property int tab
                required property string title
                required property string tooltip
                readonly property bool chosen: ListView.isCurrentItem
                width: Math.min(245, Math.max(78, caption.implicitWidth + 40))
                height: tabs.height
                color: chosen ? tabs.palette.base : tabs.palette.alternateBase
                border.color: tabs.palette.midlight
                radius: 3
                Accessible.role: Accessible.PageTab
                Accessible.name: title
                Accessible.selected: chosen
                ToolTip.visible: area.containsMouse && !area.pressed
                ToolTip.text: tooltip
                ToolTip.delay: 450
                Label {
                    id: caption
                    anchors.fill: parent
                    anchors.leftMargin: 10
                    anchors.rightMargin: 26
                    verticalAlignment: Text.AlignVCenter
                    text: button.title
                    textFormat: Text.PlainText
                    elide: Text.ElideRight
                    font.weight: button.chosen ? Font.DemiBold : Font.Normal
                }
                MouseArea {
                    id: area
                    anchors.fill: parent
                    anchors.rightMargin: 23
                    acceptedButtons: Qt.LeftButton | Qt.MiddleButton
                    hoverEnabled: true
                    preventStealing: true
                    property real origin
                    onPressed: mouse => {
                        origin = mouse.x;
                        if (mouse.button === Qt.LeftButton)
                            root.select(button.tab);
                    }
                    onReleased: mouse => {
                        if (mouse.button === Qt.MiddleButton) {
                            root.closeTab(button.tab);
                        } else if (Math.abs(origin - mouse.x) > 6) {
                            const x = mapToItem(tabs.contentItem, mouse.x, 0).x;
                            const to = tabs.indexAt(Math.min(tabs.contentWidth - 1, Math.max(0, x)), 4);
                            if (to >= 0)
                                root.move(button.index, to);
                        }
                    }
                }
                ToolButton {
                    anchors.right: parent.right
                    width: 23
                    height: parent.height
                    padding: 0
                    text: "×"
                    Accessible.name: qsTr("Закрыть вкладку %1").arg(button.title)
                    onClicked: root.closeTab(button.tab)
                }
            }
        }
    }

    Button {
        objectName: "addSession"
        text: qsTr("+  Новая сессия")
        Layout.preferredHeight: 25
        ToolTip.visible: hovered
        ToolTip.text: "Ctrl+N"
        onClicked: root.newSession()
    }
    Button {
        text: qsTr("Настройки")
        objectName: "workspaceSettings"
        Layout.preferredHeight: 25
        ToolTip.visible: hovered
        ToolTip.text: qsTr("Настройки приложения (Ctrl+,)")
        onClicked: root.settings()
    }
}

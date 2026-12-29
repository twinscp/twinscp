import QtQuick
import QtTest
import "../../qml"

Item {
    id: root
    width: 820
    height: 130

    Component {
        id: factory
        FileHeader { width: 800; height: 32; remote: true; bytes: false }
    }

    TestCase {
        name: "FileHeader"
        when: windowShown
        SignalSpy { id: sortSpy; signalName: "sortRequested" }

        function test_sort_data() {
            return [{tag:"size", column:1}, {tag:"modified", column:2}, {tag:"mode", column:3}]
        }

        function test_sort(row) {
            const header = createTemporaryObject(factory, root)
            verify(!!header, "Component exists")
            const cell = findChild(header, "sort" + row.column)
            verify(!!cell, "Object exists")
            sortSpy.target = header
            sortSpy.clear()
            mouseClick(cell)
            tryCompare(sortSpy, "count", 1)
            tryCompare(header, "column", row.column)
            tryCompare(header, "descending", false)
            mouseClick(cell)
            tryCompare(sortSpy, "count", 2)
            tryCompare(header, "descending", true)
        }

        function test_layout() {
            const header = createTemporaryObject(factory, root)
            verify(!!header, "Component exists")
            const before = header.nameWidth
            header.remote = false
            compare(header.nameWidth, before + header.modeWidth)
            header.bytes = true
            compare(header.sizeWidth, 128)
            header.bytes = false
            compare(header.sizeWidth, 84)
        }
    }
}

import QtQuick
import QtTest
import "../../qml"

Item {
    id: root
    width: 800
    height: 700

    Component {
        id: factory
        FilePrompt {  }
    }

    TestCase {
        name: "FilePrompt"
        when: windowShown
        property var prompt
        SignalSpy { id: confirmSpy; signalName: "confirmed" }

        function init() {
            prompt = createTemporaryObject(factory, root)
            verify(!!prompt, "Component exists")
            confirmSpy.target = prompt
            confirmSpy.clear()
        }

        function ask(key, count) {
            const indices = Array.from({length: count}, (_, i) => i)
            const preview = indices.slice(0, 10).map(i => "Файл #" + i)
            prompt.ask({key: key, tab: 4, revision: 3, selection: {selected: indices, preview: preview}},
                       "/data", "Operation")
            tryCompare(prompt, "opened", true)
        }

        function test_cancel_data() {
            return [{tag:"move", key:6}, {tag:"create", key:7}, {tag:"delete", key:8}]
        }

        function test_cancel(row) {
            ask(row.key, 1)
            prompt.reject()
            tryCompare(prompt, "visible", false)
            compare(confirmSpy.count, 0)
        }

        function test_edit_data() {
            return [{tag:"rename", key:6, count:1}, {tag:"move", key:6, count:2},
                    {tag:"mkdir", key:7, count:0}]
        }

        function test_edit(row) {
            ask(row.key, row.count)
            const field = findChild(prompt, "operationName")
            verify(!!field, "Object exists")
            compare(field.text, row.count === 1 ? "Файл #0" : "")
            field.focus = true
            field.text = "Отчёт 02 & 03"
            prompt.accept()
            tryCompare(confirmSpy, "count", 1)
            const op = confirmSpy.signalArguments[0][0]
            compare(op.value, "Отчёт 02 & 03")
            compare(op.tab, 4)
            compare(op.revision, 3)
            verify(!op.confirmed)
        }

        function test_delete() {
            ask(8, 15)
            verify(prompt.description.includes("/data"))
            verify(prompt.description.includes("15"))
            verify(!prompt.description.includes("Файл #10"))
            prompt.accept()
            tryCompare(confirmSpy, "count", 1)
            const op = confirmSpy.signalArguments[0][0]
            verify(op.confirmed)
            compare(op.selection.selected.length, 15)
            compare(op.value, "")
        }
    }
}

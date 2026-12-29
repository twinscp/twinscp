import QtQuick
import QtTest
import "../../qml"

Item {
    id: root
    width: 800
    height: 700

    Component {
        id: factory
        SessionForm { width: 660; folders: ["Work", "Work/Web"]; route: "direct"; probing: false }
    }

    TestCase {
        name: "SessionForm"
        when: windowShown
        property var form
        SignalSpy { id: probeSpy; signalName: "probeRequested" }

        function field(name) {
            const control = findChild(form, name)
            verify(!!control, "Object exists")
            return control
        }

        function init() {
            form = createTemporaryObject(factory, root)
            verify(!!form, "Component exists")
            form.load({id: "1", folder: "Work/Web", host: "test.invalid", name: "dev",
                       protocol: "SFTP", port: 22, user: "tester", auth: "password",
                       password: "example", remember: true, use_config: false, key: "",
                       local: "/src", remote: "/srv", remember_folders: true,
                       strict: true, remember_host: false, max_channels: 5, timeout: 0,
                       keepalive: 30, proxy: "", proxy_port: 1080})
        }

        function select(name, index) {
            const combo = field(name)
            combo.currentIndex = index
            combo.activated(index)
        }

        function test_protocol_data() {
            return [{tag: "scp", index: 1, port: 22}, {tag: "ftp", index: 2, port: 21},
                    {tag: "explicit", index: 3, port: 21}, {tag: "implicit", index: 3, port: 990}]
        }

        function test_protocol(row) {
            select("protocol", row.index)
            if (row.tag === "implicit")
                select("tls", 1)
            compare(form.values().port, row.port)
            compare(form.values().password, "")
            verify(!form.values().remember)
            compare(field("tls").visible, row.index === 3)
            compare(field("auth").visible, row.index === 1)
            field("port").value = 2222
            select("protocol", 0)
            compare(form.values().port, 2222)
        }

        function test_draftAndHistory() {
            compare(form.directory, "Work/Web")
            const remember = field("rememberFolders")
            verify(remember.checked)
            remember.click()
            const original = form.values()
            verify(!original.remember_folders)
            form.setPath("local", "D:/Проект #2")
            form.setPath("local", "")
            field("host").text = "second.invalid"
            form.load(original)
            compare(form.values(), original)
        }

        function test_agentAndKey() {
            select("auth", 2)
            verify(form.values().use_config)
            verify(!field("config").enabled)
            verify(!field("password").visible)
            select("auth", 1)
            verify(!form.values().use_config)
            verify(field("config").enabled)
            form.setPath("key", "/home/user/.ssh/key #1")
            compare(form.values().key, "/home/user/.ssh/key #1")
            verify(field("passphrase").visible)
        }

        function test_proxyOverride() {
            compare(form.values().proxy, "")
            field("inherit").click()
            compare(form.values().proxy, "direct")
            select("proxy", 1)
            field("proxyHost").text = "proxy.invalid"
            compare(form.values().proxy_port, 8080)
            field("inherit").click()
            compare(form.values().proxy, "")
            field("inherit").click()
            compare(form.values().proxy, "HTTP")
            compare(form.values().proxy_host, "proxy.invalid")
            select("proxy", 3)
            compare(form.values().proxy_port, 1080)
        }

        function test_limits() {
            field("channels").value = 80
            field("timeout").value = 9999
            compare(form.values().max_channels, 32)
            compare(form.values().timeout, 600)
            field("channels").value = 0
            field("timeout").value = 0
            compare(form.values().max_channels, 1)
            compare(form.values().timeout, 0)
            compare(field("timeout").displayText, qsTr("Автоматически"))
        }

        function test_probe() {
            probeSpy.target = form
            probeSpy.clear()
            const before = form.values()
            field("probe").click()
            tryCompare(probeSpy, "count", 1)
            compare(form.values(), before)
        }
    }
}

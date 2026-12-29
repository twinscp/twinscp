pragma ComponentBehavior: Bound
import QtQuick
import QtTest
import "../../qml"

Item {
    id: root
    width: 800
    height: 700

    Component {
        id: factory
        ProxyPreferences { width: root.width; height: root.height }
    }

    TestCase {
        name: "ProxyPreferences"
        when: windowShown
        property var page
        SignalSpy { id: probeSpy; signalName: "probe" }
        SignalSpy { id: warningSpy; signalName: "warning" }

        function field(name) {
            const item = findChild(page, name)
            verify(!!item, "Object exists")
            return item
        }

        function init() {
            page = createTemporaryObject(factory, root)
            verify(!!page, "Component exists")
            page.load({proxy: "SOCKS5", proxy_host: "localhost", proxy_port: 1080,
                       proxy_user: "tester", proxy_password: "draft", proxy_remember: true})
        }

        function test_probeAndRetry() {
            probeSpy.target = page
            probeSpy.clear()
            field("testHost").text = "server.invalid"
            const button = field("testTunnel")
            button.click()
            tryCompare(probeSpy, "count", 1)
            verify(!button.enabled)
            const request = JSON.parse(probeSpy.signalArguments[0][0])
            compare(request.host, "server.invalid")
            compare(request.port, 443)
            compare(request.proxy_password, "draft")
            page.tested("error")
            compare(field("probeResult").text, "error")
            verify(button.enabled)
            button.click()
            tryCompare(probeSpy, "count", 2)
            compare(field("probeResult").text, "")
            page.tested("success")
            compare(field("probeResult").text, "success")
        }

        function test_staleResult_data() {
            return ["proxyUser", "testHost", "proxyHost", "proxyPassword"].map(s => ({tag:s}))
        }

        function test_staleResult(row) {
            field("testTunnel").click()
            verify(page.testing)
            field(row.tag).text = "changed"
            page.tested("obsolete")
            verify(!page.testing)
            compare(field("probeResult").text, "")
        }

        function test_validate_data() {
            return [{tag:"proxyHost"}, {tag:"proxyUser"}]
        }

        function test_validate(row) {
            warningSpy.target = page
            warningSpy.clear()
            field(row.tag).text = " "
            field("testTunnel").click()
            tryCompare(warningSpy, "count", 1)
            verify(!page.testing)
        }

        function test_credentials_data() {
            return [{tag:"host"}, {tag:"port"}, {tag:"direct"}, {tag:"SOCKS4"}]
        }

        function test_credentials(row) {
            verify(page.values().proxy_remember)
            if (row.tag === "host")
                field("proxyHost").text = "other.invalid"
            else if (row.tag === "port")
                field("proxyPort").value = 9000
            else {
                const proxy = field("proxyType")
                proxy.currentIndex = row.tag === "direct" ? 0 : 2
                proxy.activated(proxy.currentIndex)
                verify(!field("proxyPassword").enabled)
                compare(field("testTunnel").enabled, row.tag === "SOCKS4")
            }
            compare(page.values().proxy_password, "")
            verify(!page.values().proxy_remember)
        }
    }
}

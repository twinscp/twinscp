pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

PreferencesPage {
    id: root
    readonly property var kinds: ["", "HTTP", "SOCKS4", "SOCKS5"]
    readonly property string kind: kinds[proxy.currentIndex] ?? ""
    readonly property bool usePassword: kind === "HTTP" || kind === "SOCKS5"
    property bool testing: false
    property bool stale: false
    signal probe(string request)
    signal warning(string message)
    heading: qsTr("Глобальный прокси")
    description: qsTr("Чтобы применить эти настройки, включите «Использовать системный прокси» в разделе «HTTP/SOCKS-прокси» нужной сессии.")

    function clearPassword(): void {
        password.clear();
        remember.checked = false;
        invalidate();
    }

    function invalidate(): void {
        stale = true;
        result.text = "";
    }

    function load(s: var): void {
        invalidate();
        proxy.currentIndex = kinds.indexOf(s.proxy);
        host.text = s.proxy_host;
        port.value = s.proxy_port;
        username.text = s.proxy_user;
        password.text = s.proxy_password;
        remember.checked = s.proxy_remember;
    }

    function values(): var {
        return {proxy: kind, proxy_host: host.text, proxy_port: port.value, proxy_user: username.text,
                proxy_password: usePassword ? password.text : "", proxy_remember: remember.checked};
    }

    function validate(): bool {
        if (kind && !host.text.trim()) {
            host.forceActiveFocus();
            warning(qsTr("Укажите хост прокси."));
            return false;
        }
        if (password.text && !username.text.trim()) {
            username.forceActiveFocus();
            warning(qsTr("Для входа по паролю укажите имя пользователя."));
            return false;
        }
        return true;
    }

    function tested(message: string): void {
        testing = false;
        if (!stale)
            result.text = message;
    }

    PreferenceSection { title: qsTr("Сервер") }
    GridLayout {
        columns: 2
        columnSpacing: 14
        rowSpacing: 10
        Layout.fillWidth: true
        Label { text: qsTr("Тип прокси") }
        ComboBox {
            id: proxy
            objectName: "proxyType"
            Layout.fillWidth: true
            model: [qsTr("Без прокси"), "HTTP CONNECT", "SOCKS4", "SOCKS5"]
            onActivated: {
                root.clearPassword();
                if ([1, 1080, 8080].includes(port.value))
                    port.value = root.kind === "HTTP" ? 8080 : 1080;
            }
        }
        Label { text: qsTr("Хост") }
        RowLayout {
            enabled: !!root.kind
            FormField {
                id: host
                objectName: "proxyHost"
                placeholderText: "proxy.example.org"
                onTextChanged: root.clearPassword()
            }
            Label { text: qsTr("Порт") }
            NumberField {
                id: port
                objectName: "proxyPort"
                onValueChanged: root.clearPassword()
            }
        }
    }
    PreferenceSection { title: qsTr("Аутентификация") }
    GridLayout {
        columns: 2
        columnSpacing: 14
        rowSpacing: 10
        Layout.fillWidth: true
        Label { text: qsTr("Пользователь") }
        FormField {
            id: username
            objectName: "proxyUser"
            enabled: !!root.kind
            placeholderText: qsTr("Необязательно")
            onTextChanged: root.invalidate()
        }
        Label { text: qsTr("Пароль") }
        FormField {
            id: password
            objectName: "proxyPassword"
            enabled: root.usePassword
            echoMode: TextInput.Password
            rightPadding: 30
            onTextChanged: {
                if (!text)
                    remember.checked = false;
                root.invalidate();
            }
            ToolButton {
                anchors.right: parent.right
                anchors.verticalCenter: parent.verticalCenter
                visible: password.length > 0
                text: "×"
                Accessible.name: qsTr("Очистить пароль")
                onClicked: root.clearPassword()
            }
        }
    }
    CheckBox {
        id: remember
        objectName: "proxyRemember"
        enabled: root.usePassword
        text: qsTr("Сохранить пароль в системном хранилище")
    }
    Label {
        Layout.fillWidth: true
        wrapMode: Text.Wrap
        text: qsTr("Без сохранения пароль доступен до выхода из TwinSCP. SOCKS4 использует только имя пользователя.")
    }
    PreferenceSection { title: qsTr("Проверка через прокси") }
    RowLayout {
        enabled: !!root.kind
        Label { text: qsTr("Целевой хост") }
        FormField {
            id: target
            objectName: "testHost"
            text: "example.com"
            placeholderText: qsTr("Имя хоста или IP-адрес")
            ToolTip.visible: hovered
            ToolTip.text: qsTr("Сервер, к которому прокси должен открыть TCP-соединение")
            onTextChanged: root.invalidate()
        }
        Label { text: qsTr("Порт") }
        NumberField {
            id: targetPort
            value: 443
            onValueChanged: root.invalidate()
        }
    }
    RowLayout {
        Button {
            objectName: "testTunnel"
            enabled: !!root.kind && !root.testing
            text: root.testing ? qsTr("Проверка…") : qsTr("Проверить подключение")
            ToolTip.visible: hovered
            ToolTip.text: qsTr("Открыть туннель с текущими параметрами без сохранения настроек")
            onClicked: {
                if (!root.validate())
                    return;
                const request = root.values();
                request.host = target.text;
                request.port = targetPort.value;
                root.invalidate();
                root.stale = false;
                root.testing = true;
                root.probe(JSON.stringify(request));
            }
        }
        TextEdit {
            id: result
            objectName: "probeResult"
            Layout.fillWidth: true
            color: palette.text
            textFormat: TextEdit.PlainText
            readOnly: true
            selectByMouse: true
            wrapMode: TextEdit.Wrap
        }
    }
}

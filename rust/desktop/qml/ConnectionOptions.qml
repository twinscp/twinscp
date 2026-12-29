import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

ColumnLayout {
    id: root
    required property string protocol
    required property string route
    readonly property bool ssh: protocol === "SFTP" || protocol === "SCP"
    readonly property var kinds: ["direct", "HTTP", "SOCKS4", "SOCKS5"]
    signal proxyRequested()

    function load(s: var): void {
        limit.value = s.max_channels;
        timeout.value = s.timeout;
        alive.checked = !!s.keepalive;
        interval.value = s.keepalive || 30;
        strict.checked = s.strict;
        trust.checked = s.remember_host;
        inherit.checked = s.proxy === "";
        proxy.currentIndex = Math.max(0, kinds.indexOf(s.proxy));
        port.value = s.proxy_port || 1080;
        host.text = s.proxy_host || "";
        user.text = s.proxy_user || "";
        password.text = s.proxy_password || "";
    }

    function values(): var {
        return {
            max_channels: limit.value, timeout: timeout.value,
            keepalive: alive.checked ? interval.value : 0,
            strict: strict.checked, remember_host: trust.checked,
            proxy: inherit.checked ? "" : kinds[proxy.currentIndex],
            proxy_host: host.text, proxy_user: user.text,
            proxy_port: port.value, proxy_password: password.text
        };
    }

    spacing: 8
    SectionHeader {
        id: params
        title: qsTr("Параметры подключения")
    }
    GridLayout {
        columns: 2
        visible: params.expanded
        Layout.leftMargin: 24
        columnSpacing: 12
        Label {
            text: root.ssh ? qsTr("Максимум %1-каналов").arg(root.protocol)
                           : qsTr("Максимум %1-соединений").arg(root.protocol)
        }
        NumberField {
            id: limit
            objectName: "channels"
            to: 32
            ToolTip.visible: hovered
            ToolTip.text: root.ssh ? qsTr("Каналы открываются по мере необходимости в одном SSH-соединении.")
                                   : qsTr("Для параллельных операций FTP открывает отдельные соединения.")
        }
        Label { text: qsTr("Тайм-аут") }
        NumberField {
            id: timeout
            objectName: "timeout"
            automatic: true
            seconds: true
            to: 600
            ToolTip.visible: hovered
            ToolTip.text: qsTr("Время ожидания подключения и ответа сервера. По умолчанию от 12 до 30 секунд.")
        }
        RowLayout {
            Layout.columnSpan: 2
            visible: root.ssh
            CheckBox { id: alive; text: qsTr("Отправлять keep-alive каждые") }
            NumberField { id: interval; seconds: true; to: 86400; enabled: alive.checked }
        }
        CheckBox {
            id: strict
            Layout.columnSpan: 2
            visible: root.ssh
            text: qsTr("Принимать только известные ключи серверов")
        }
        CheckBox {
            id: trust
            Layout.columnSpan: 2
            visible: root.ssh
            enabled: !strict.checked
            text: qsTr("Сохранять подтверждённые ключи с хешированием имён хостов")
        }
    }
    SectionHeader {
        id: proxySection
        title: qsTr("HTTP/SOCKS-прокси")
    }
    GridLayout {
        columns: 2
        visible: proxySection.expanded
        Layout.leftMargin: 24
        Layout.fillWidth: true
        columnSpacing: 12
        rowSpacing: 7
        RowLayout {
            Layout.columnSpan: 2
            CheckBox {
                id: inherit
                objectName: "inherit"
                text: qsTr("Использовать системный прокси")
                ToolTip.visible: hovered
                ToolTip.text: qsTr("Использовать глобальный прокси из настроек TwinSCP")
            }
            Button {
                text: qsTr("Настройки глобального прокси…")
                Layout.preferredHeight: 26
                onClicked: root.proxyRequested()
            }
        }
        Label {
            visible: inherit.checked
            Layout.columnSpan: 2
            Layout.fillWidth: true
            wrapMode: Text.Wrap
            textFormat: Text.PlainText
            text: root.route
        }
        Label { visible: !inherit.checked; text: qsTr("Прокси") }
        ComboBox {
            id: proxy
            objectName: "proxy"
            readonly property bool manual: !inherit.checked && currentIndex > 0
            Layout.fillWidth: true
            Layout.preferredHeight: 28
            visible: !inherit.checked
            model: [qsTr("Без прокси"), "HTTP", "SOCKS4", "SOCKS5"]
            onActivated: {
                password.clear();
                port.value = currentIndex === 1 ? 8080 : 1080;
            }
        }
        Label { visible: proxy.manual; text: qsTr("Хост") }
        RowLayout {
            visible: proxy.manual
            FormField { id: host; objectName: "proxyHost"; onTextEdited: password.clear() }
            Label { text: qsTr("Порт") }
            NumberField { id: port; objectName: "proxyPort"; onValueModified: password.clear() }
        }
        Label { visible: proxy.manual; text: qsTr("Пользователь") }
        FormField { id: user; visible: proxy.manual }
        Label { visible: proxy.manual; text: qsTr("Пароль") }
        FormField {
            id: password
            visible: proxy.manual
            enabled: proxy.currentIndex !== 2
            placeholderText: qsTr("Только в памяти")
            echoMode: TextInput.Password
        }
    }
}

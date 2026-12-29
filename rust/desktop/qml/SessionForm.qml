import QtQuick
import QtQuick.Controls
import QtQuick.Layouts

ColumnLayout {
    id: root
    required property var folders
    required property string route
    required property bool probing
    readonly property bool ftp: protocol.currentIndex >= 2
    readonly property bool ftps: protocol.currentIndex === 3
    readonly property bool useKey: !ftp && auth.currentIndex === 1
    readonly property bool agent: !ftp && auth.currentIndex === 2
    readonly property string directory: folders[folder.currentIndex - 1] || ""
    readonly property var methods: ["password", "key", "agent"]
    property int previousPort: 22
    property string sid
    property string initial
    signal probeRequested()
    signal proxyRequested()
    signal browse(string field)

    function setPath(field: string, path: string): void {
        if (path)
            (field === "key" ? key : field === "ca_file" ? ca : local).text = path;
    }

    function updatePort(): void {
        const standard = !ftp ? 22 : ftps && tls.currentIndex === 1 ? 990 : 21;
        if (port.value === previousPort)
            port.value = standard;
        previousPort = standard;
    }

    function selectProtocol(): void {
        updatePort();
        password.text = "";
        password.remember = false;
        conceal();
    }

    function conceal(): void {
        password.conceal();
        phrase.conceal();
    }

    function focusName(): void { name.forceActiveFocus(); }

    function load(s: var): void {
        sid = s.id;
        name.text = s.name || "";
        folder.currentIndex = folders.indexOf(s.folder) + 1;
        protocol.currentIndex = protocol.model.indexOf(s.protocol);
        tls.currentIndex = s.tls_mode === "implicit" ? 1 : 0;
        updatePort();
        port.value = s.port;
        ca.text = s.ca_file || "";
        host.text = s.host || "";
        user.text = s.user;
        auth.currentIndex = methods.indexOf(s.auth);
        password.text = s.password || "";
        phrase.text = s.passphrase || "";
        password.remember = !!s.remember && s.auth === "password";
        phrase.remember = !!s.remember && s.auth === "key";
        key.text = s.key;
        config.preference = s.use_config;
        local.text = s.local;
        remote.text = s.remote;
        remember.checked = s.remember_folders;
        options.load(s);
        conceal();
        initial = sid ? "" : JSON.stringify(values());
    }

    function values(): var {
        return Object.assign(options.values(), {
            id: sid, name: name.text, folder: directory, protocol: protocol.currentText,
            port: port.value, tls_mode: tls.currentIndex === 1 ? "implicit" : "explicit",
            ca_file: ca.text, host: host.text, user: user.text,
            auth: methods[auth.currentIndex], key: key.text, password: password.text,
            passphrase: phrase.text, use_config: config.checked,
            remember: useKey ? phrase.remember : !agent && password.remember,
            local: local.text, remote: remote.text, remember_folders: remember.checked
        });
    }

    spacing: 9
    GridLayout {
        columns: 2
        columnSpacing: 13
        rowSpacing: 8
        Layout.fillWidth: true

        Label { text: qsTr("Название") }
        FormField {
            id: name
            objectName: "name"
            placeholderText: qsTr("По умолчанию — имя хоста")
        }
        Label { text: qsTr("Папка") }
        ComboBox {
            id: folder
            objectName: "folder"
            Layout.preferredHeight: 28
            Layout.fillWidth: true
            Layout.preferredWidth: 200
            model: [qsTr("Корень")].concat(root.folders)
        }
        Label { text: qsTr("Протокол") }
        ComboBox {
            id: protocol
            objectName: "protocol"
            Layout.fillWidth: true
            Layout.preferredHeight: 28
            model: ["SFTP", "SCP", "FTP", "FTPS"]
            onActivated: root.selectProtocol()
        }
        Label { visible: root.ftps; text: qsTr("Режим TLS") }
        ComboBox {
            id: tls
            objectName: "tls"
            visible: root.ftps
            Layout.fillWidth: true
            Layout.preferredHeight: 28
            model: [qsTr("Явный TLS (AUTH TLS)"), qsTr("Неявный TLS")]
            onActivated: root.updatePort()
        }
        Label { visible: root.ftps; text: qsTr("Сертификат CA") }
        FormField {
            id: ca
            visible: root.ftps
            placeholderText: qsTr("Системные центры доверия или дополнительный PEM")
            browseTitle: qsTr("Выбрать сертификат CA")
            onBrowseRequested: root.browse("ca_file")
        }
        Item { visible: warning.visible }
        Label {
            id: warning
            visible: protocol.currentIndex === 2
            text: qsTr("FTP передаёт пароль и файлы без шифрования.")
        }
        Label { text: qsTr("Хост") }
        RowLayout {
            spacing: 9
            FormField { id: host; objectName: "host"; placeholderText: "example.org" }
            Label { text: qsTr("Порт") }
            NumberField { id: port; objectName: "port"; value: 22 }
        }
        Label { text: qsTr("Пользователь") }
        FormField { id: user; objectName: "user"; placeholderText: root.ftp ? "anonymous" : "" }
        Label { visible: !root.ftp; text: qsTr("Аутентификация") }
        ComboBox {
            id: auth
            objectName: "auth"
            visible: !root.ftp
            Layout.fillWidth: true
            Layout.preferredHeight: 28
            model: [qsTr("Пароль"), qsTr("Приватный ключ OpenSSH"), qsTr("Конфигурация OpenSSH и SSH-агент")]
            onActivated: root.conceal()
        }
        Label { visible: password.visible; text: password.title }
        SecretField {
            id: password
            visible: !root.useKey && !root.agent
            objectName: "password"
            title: qsTr("Пароль")
        }
        Label { visible: root.useKey; text: qsTr("Приватный ключ") }
        FormField {
            id: key
            objectName: "key"
            visible: root.useKey
            placeholderText: qsTr("Путь к файлу ключа")
            browseTitle: qsTr("Выбрать ключ")
            onBrowseRequested: root.browse("key")
        }
        Label { visible: root.useKey; text: phrase.title }
        SecretField {
            id: phrase
            objectName: "passphrase"
            visible: root.useKey
            title: qsTr("Фраза ключа")
        }
        Item { visible: !root.ftp }
        CheckBox {
            id: config
            property bool preference: true
            objectName: "config"
            visible: !root.ftp
            enabled: !root.agent
            checked: root.agent || preference
            onToggled: preference = checked
            text: qsTr("Использовать ~/.ssh/config")
            Layout.preferredHeight: 24
        }
        Item {}
        Button {
            objectName: "probe"
            text: root.probing ? qsTr("Проверка…") : qsTr("Проверить подключение")
            Layout.preferredHeight: 25
            onClicked: root.probeRequested()
        }
        Label { text: qsTr("Локальный каталог") }
        FormField {
            id: local
            objectName: "local"
            placeholderText: qsTr("Домашний каталог")
            browseTitle: qsTr("Выбрать каталог")
            onBrowseRequested: root.browse("local")
        }
        Label { text: qsTr("Удалённый каталог") }
        FormField { id: remote; objectName: "remote"; placeholderText: qsTr("Домашний каталог на сервере") }
        Item {}
        CheckBox {
            id: remember
            objectName: "rememberFolders"
            text: qsTr("Запоминать последние открытые каталоги")
            Layout.preferredHeight: 24
            ToolTip.visible: hovered
            ToolTip.text: qsTr("Если снять галочку и сохранить сессию, история очистится.")
        }
    }

    ConnectionOptions {
        id: options
        Layout.fillWidth: true
        protocol: protocol.currentText
        route: root.route
        onProxyRequested: root.proxyRequested()
    }
}

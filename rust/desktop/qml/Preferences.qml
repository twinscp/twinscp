pragma ComponentBehavior: Bound

import QtQuick
import QtQuick.Controls
import QtQuick.Controls.Basic as Basic
import QtQuick.Layouts
import QtQuick.Dialogs as Native
import TwinSCP

ApplicationWindow {
    id: root
    title: qsTr("TwinSCP — Настройки")
    width: Math.min(860, Screen.desktopAvailableWidth - 50)
    height: Math.min(590, Screen.desktopAvailableHeight - 75)
    minimumWidth: Math.min(765, Screen.desktopAvailableWidth - 50)
    minimumHeight: Math.min(370, Screen.desktopAvailableHeight - 75)
    visible: true
    font.pointSize: metrics.font.pointSize
    FontMetrics { id: metrics }

    property bool saving: false
    property bool saved: false
    property int section: 0
    readonly property var methods: ["password", "key", "agent"]
    readonly property bool canAct: !saving && !saved && !notice.visible && !filePicker.visible && !folderPicker.visible

    function load(reset: bool): void {
        const s = JSON.parse(backend.initial(reset));
        const d = s.defaults;
        swap.checked = s.swap_panels;
        hidden.checked = s.show_hidden;
        natural.checked = s.natural_sort;
        folders.checked = s.folders_by_name;
        action.currentIndex = s.double_click === "view" ? 1 : 0;
        sizeFormat.currentIndex = s.size_in_bytes ? 1 : 0;
        protocol.currentIndex = protocol.find(d.protocol);
        tls.currentIndex = d.tls_mode === "implicit" ? 1 : 0;
        port.value = d.port;
        user.text = d.user;
        local.text = d.local;
        remote.text = d.remote;
        rememberFolders.checked = d.remember_folders;
        channels.value = d.max_channels;
        timeout.value = d.timeout;
        auth.currentIndex = methods.indexOf(d.auth);
        key.text = d.key;
        config.checked = d.use_config || d.auth === "agent";
        strict.checked = d.strict;
        rememberHost.checked = d.remember_host;
        keepalive.value = d.keepalive;
        proxy.load(s);
        editor.editText = s.editor;
        upload.checked = s.auto_upload;
        days.value = s.retention_days;
        wrap.checked = s.wrap_text;
        fontSize.value = s.font_size;
        tabWidth.value = s.tab_width;
        scaleMode.currentIndex = s.fit_image ? 0 : 1;
    }

    function values(): var {
        return Object.assign(proxy.values(), {
            defaults: {
                protocol: protocol.currentText, tls_mode: tls.currentIndex ? "implicit" : "explicit",
                port: port.value, user: user.text, local: local.text, remote: remote.text,
                remember_folders: rememberFolders.checked, max_channels: channels.value,
                timeout: timeout.value, auth: methods[auth.currentIndex], key: key.text,
                use_config: config.checked, strict: strict.checked, remember_host: rememberHost.checked,
                keepalive: keepalive.value
            },
            swap_panels: swap.checked, show_hidden: hidden.checked, natural_sort: natural.checked,
            folders_by_name: folders.checked, double_click: action.currentIndex ? "view" : "edit",
            size_in_bytes: sizeFormat.currentIndex === 1, editor: editor.editText, auto_upload: upload.checked,
            retention_days: days.value, wrap_text: wrap.checked, font_size: fontSize.value,
            tab_width: tabWidth.value, fit_image: scaleMode.currentIndex === 0
        });
    }

    function warn(title: string, message: string): void {
        notice.title = title;
        noticeText.text = message;
        notice.open();
    }

    function save(): void {
        if (!canAct)
            return;
        saveButton.forceActiveFocus();
        if (!backend.validEditor(editor.editText)) {
            section = 4;
            editor.forceActiveFocus();
            warn(qsTr("Редактор"), qsTr("Сначала укажите исполняемый файл редактора."));
            return;
        }
        if (!proxy.validate())
            return;
        saving = backend.save(JSON.stringify(values()));
        if (!saving)
            warn(title, qsTr("Не удалось запустить сохранение."));
    }

    PreferencesModel {
        id: backend
        onFinished: (success, message) => {
            root.saving = false;
            root.saved = success;
            if (message) {
                if (!success && proxy.values().proxy_remember)
                    root.section = 3;
                root.warn(success ? qsTr("Системное хранилище") : qsTr("Ошибка сохранения"), message);
            } else if (success) {
                root.close();
            }
        }
        onTested: message => proxy.tested(message)
    }
    Component.onCompleted: {
        load(false);
        section = backend.proxyPage() ? 3 : 0;
        navigation.forceActiveFocus();
    }
    onClosing: event => { event.accepted = !saving; }
    onActiveFocusItemChanged: {
        const page = pages.children[root.section] as PreferencesPage;
        const item = activeFocusItem;
        if (!page || !item)
            return;
        let ancestor = item.parent;
        while (ancestor && ancestor !== page)
            ancestor = ancestor.parent;
        if (!ancestor)
            return;
        const y = item.mapToItem(page.contentItem, 0, 0).y;
        if (y < page.contentY)
            page.contentY = Math.max(0, y - 4);
        else if (y + item.height > page.contentY + page.height)
            page.contentY = Math.max(0, y + item.height - page.height + 4);
    }
    Shortcut { sequence: "Escape"; enabled: root.canAct; onActivated: root.close() }
    Shortcut { sequences: ["Return", "Enter"]; enabled: root.canAct; onActivated: root.save() }

    component Form: GridLayout {
        Layout.fillWidth: true
        columns: 2
        columnSpacing: 14
        rowSpacing: 10
    }
    component Note: Label {
        wrapMode: Text.Wrap
        Layout.fillWidth: true
    }
    component Options: ComboBox {
        Layout.fillWidth: true
    }

    ColumnLayout {
        anchors.fill: parent
        anchors.margins: 14
        anchors.bottomMargin: 12
        spacing: 12
        enabled: !root.saving && !root.saved
        RowLayout {
            spacing: 18
            Layout.fillHeight: true
            Rectangle {
                Layout.fillHeight: true
                Layout.preferredWidth: Math.max(187, metrics.advanceWidth("SFTP, SCP и SSH") + 64)
                radius: 6
                color: root.palette.base
                border.color: root.palette.midlight
                ListView {
                    id: navigation
                    anchors.fill: parent
                    anchors.margins: 5
                    Accessible.name: qsTr("Разделы настроек")
                    clip: true
                    spacing: 4
                    currentIndex: root.section
                    onCurrentIndexChanged: if (currentIndex >= 0) root.section = currentIndex
                    model: [
                        [qsTr("Панели"), "M3 4H21V20H3Z M12 4V20 M3 9H21"],
                        [qsTr("Подключения"), "M3 3H21V16H3Z M12 16V21 M8 21H16"],
                        [qsTr("SFTP, SCP и SSH"), "M3 4H21V20H3Z M7 9L10 12L7 15 M13 15H17"],
                        [qsTr("Прокси"), "M9 3H15V9H9Z M12 9V12H5V15 M12 12H19V15 M2 15H8V21H2Z M16 15H22V21H16Z"],
                        [qsTr("Редактор"), "M4 15L16 3L21 8L9 20L3 21Z M13 6L18 11"],
                        [qsTr("Просмотр"), "M2 12Q12 -3 22 12Q12 27 2 12Z M15 12A3 3 0 1 1 9 12A3 3 0 1 1 15 12Z"]
                    ]
                    delegate: Basic.ItemDelegate {
                        id: item
                        required property int index
                        required property var modelData
                        width: navigation.width
                        highlighted: root.section === index
                        text: modelData[0]
                        padding: 6
                        leftPadding: 9
                        spacing: 8
                        icon.color: highlighted ? palette.highlightedText : palette.text
                        icon.width: 18
                        icon.height: 18
                        icon.source: "data:image/svg+xml;utf8," + encodeURIComponent(
                            '<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24"><path d="'
                            + modelData[1] + '" stroke="black" fill="none" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>')
                        background: Rectangle {
                            radius: 4
                            color: item.highlighted ? item.palette.highlight
                                   : item.hovered ? item.palette.alternateBase : "transparent"
                        }
                        onClicked: {
                            root.section = index;
                            navigation.forceActiveFocus();
                        }
                    }
                }
            }
            StackLayout {
                id: pages
                currentIndex: root.section
                Layout.fillWidth: true
                Layout.fillHeight: true
                PreferencesPage {
                    heading: qsTr("Файловые панели")
                    description: qsTr("Параметры отображения применяются к обеим панелям во всех вкладках.")
                    PreferenceSection { title: qsTr("Вид и управление") }
                    CheckBox {
                        id: swap
                        objectName: "swap"
                        text: qsTr("Показывать удалённую панель слева")
                    }
                    CheckBox {
                        id: hidden
                        text: qsTr("Показывать скрытые файлы при запуске")
                        ToolTip.text: qsTr("Ctrl+H переключает видимость до конца текущего запуска.")
                        ToolTip.visible: hovered
                    }
                    Form {
                        Label { text: qsTr("Двойной клик по файлу") }
                        Options { id: action; model: [qsTr("Редактировать (F4)"), qsTr("Просмотр (F3)")] }
                        Label { text: qsTr("Размер файлов") }
                        Options { id: sizeFormat; model: [qsTr("Кратко (KB, MB, GB)"), qsTr("В байтах")] }
                    }
                    PreferenceSection { title: qsTr("Сортировка") }
                    CheckBox { id: natural; text: qsTr("Учитывать числа в именах (file2 перед file10)") }
                    CheckBox { id: folders; text: qsTr("Всегда сортировать папки по имени") }
                }
                PreferencesPage {
                    heading: qsTr("Новые подключения")
                    description: qsTr("Эти значения подставляются при создании сессии. Сохранённые и импортированные сессии останутся без изменений.")
                    PreferenceSection { title: qsTr("Параметры по умолчанию") }
                    Form {
                        Label { text: qsTr("Протокол") }
                        Options { id: protocol; objectName: "defaultProtocol"; model: ["SFTP", "SCP", "FTP", "FTPS"] }
                        Label { text: qsTr("Режим TLS"); visible: tls.visible }
                        Options {
                            id: tls
                            objectName: "defaultTls"
                            visible: protocol.currentText === "FTPS"
                            model: [qsTr("Явный TLS (AUTH TLS)"), qsTr("Неявный TLS")]
                        }
                        Label { text: qsTr("Порт") }
                        NumberField {
                            id: port
                            objectName: "defaultPort"
                            automatic: true
                            readonly property int standard: protocol.currentIndex < 2 ? 22
                                : protocol.currentIndex === 3 && tls.currentIndex === 1 ? 990 : 21
                            zeroText: qsTr("Стандартный (%1)").arg(standard)
                            // Qt 6.8 caches SpinBox.displayText until the value changes.
                            onZeroTextChanged: {
                                if (value === 0) {
                                    value = 1;
                                    value = 0;
                                }
                            }
                            Layout.preferredWidth: 222
                            ToolTip.visible: hovered
                            ToolTip.text: qsTr("Ноль возвращает стандартный порт выбранного протокола.")
                        }
                        Label { text: qsTr("Пользователь") }
                        FormField { id: user; objectName: "defaultUser"; placeholderText: qsTr("Не задан") }
                    }
                    PreferenceSection { title: qsTr("Начальные каталоги") }
                    Form {
                        Label { text: qsTr("Локальный") }
                        FormField {
                            id: local
                            placeholderText: qsTr("Домашний каталог")
                            browseTitle: qsTr("Выбрать каталог")
                            onBrowseRequested: folderPicker.open()
                        }
                        Label { text: qsTr("Удалённый") }
                        FormField { id: remote; placeholderText: qsTr("Домашний каталог на сервере") }
                        Item {}
                        CheckBox { id: rememberFolders; text: qsTr("Запоминать последние открытые каталоги") }
                    }
                    PreferenceSection { title: qsTr("Соединение") }
                    Form {
                        Label { text: qsTr("Лимит каналов или соединений") }
                        NumberField { id: channels; to: 32 }
                        Label { text: qsTr("Тайм-аут") }
                        NumberField { id: timeout; automatic: true; seconds: true; to: 600 }
                    }
                    Note {
                        text: qsTr("SFTP и SCP используют каналы одного SSH-соединения. Для FTP и FTPS лимит задаёт число одновременных подключений на вкладку.")
                    }
                }
                PreferencesPage {
                    heading: qsTr("SFTP, SCP и SSH")
                    description: qsTr("Значения по умолчанию для новых сессий SFTP и SCP. Пароли и фразы ключей задаются в менеджере сессий.")
                    PreferenceSection { title: qsTr("Аутентификация") }
                    Form {
                        Label { text: qsTr("Способ входа") }
                        Options {
                            id: auth
                            objectName: "defaultAuth"
                            model: [qsTr("Пароль"), qsTr("Приватный ключ OpenSSH"), qsTr("Конфигурация OpenSSH и SSH-агент")]
                            onCurrentIndexChanged: if (currentIndex === 2) config.checked = true
                        }
                        Label { text: qsTr("Приватный ключ"); visible: key.visible }
                        FormField {
                            id: key
                            visible: auth.currentIndex === 1
                            placeholderText: qsTr("Выбрать при создании сессии")
                            browseTitle: qsTr("Выбрать файл")
                            onBrowseRequested: filePicker.selectEditor(false)
                        }
                    }
                    CheckBox {
                        id: config
                        objectName: "defaultConfig"
                        enabled: auth.currentIndex !== 2
                        text: qsTr("Использовать ~/.ssh/config")
                    }
                    PreferenceSection { title: qsTr("Ключи серверов") }
                    CheckBox { id: strict; text: qsTr("Принимать только известные ключи серверов") }
                    CheckBox {
                        id: rememberHost
                        enabled: !strict.checked
                        text: qsTr("Сохранять подтверждённые ключи с хешированием имён")
                    }
                    PreferenceSection { title: qsTr("Поддержание соединения") }
                    Form {
                        Label { text: qsTr("Интервал keep-alive") }
                        NumberField {
                            id: keepalive
                            automatic: true
                            seconds: true
                            zeroText: qsTr("Отключено")
                            to: 86400
                        }
                    }
                }
                ProxyPreferences {
                    id: proxy
                    onWarning: message => {
                        root.section = 3;
                        root.warn(qsTr("Прокси"), message);
                    }
                    onProbe: request => {
                        if (!backend.probe(request))
                            tested(qsTr("Не удалось запустить проверку."));
                    }
                }
                PreferencesPage {
                    heading: qsTr("Внешний редактор")
                    description: qsTr("Команда применяется при следующем открытии файла по F4.")
                    PreferenceSection { title: qsTr("Запуск") }
                    RowLayout {
                        Label { text: qsTr("Команда") }
                        Options {
                            id: editor
                            objectName: "editor"
                            editable: true
                            currentIndex: -1
                            model: ['code "{file}"', 'gedit "{file}"', 'gnome-text-editor "{file}"',
                                    'kate "{file}"', 'notepad.exe "{file}"']
                            onActivated: editText = currentText
                            Label {
                                anchors.left: parent.left
                                anchors.leftMargin: 12
                                anchors.verticalCenter: parent.verticalCenter
                                visible: !editor.editText && !editor.activeFocus
                                color: palette.placeholderText
                                text: qsTr("Автоматически")
                            }
                        }
                        ToolButton {
                            text: "×"
                            visible: !!editor.editText
                            Accessible.name: qsTr("Очистить команду")
                            onClicked: {
                                editor.currentIndex = -1;
                                editor.editText = "";
                            }
                        }
                        Button { text: qsTr("Обзор…"); onClicked: filePicker.selectEditor(true) }
                    }
                    Note {
                        text: qsTr("Вместо {file} подставится путь к файлу. Оставьте поле пустым для автоматического выбора редактора.")
                    }
                    PreferenceSection { title: qsTr("Удалённые файлы") }
                    CheckBox {
                        id: upload
                        objectName: "autoUpload"
                        text: qsTr("Автоматически загружать изменения при сохранении")
                    }
                    Note {
                        visible: !upload.checked
                        text: qsTr("Кнопка «Загрузить изменения» в строке состояния отправит сохранённые изменения текущей вкладки.")
                    }
                    Form {
                        Label { text: qsTr("Хранить рабочие копии") }
                        NumberField {
                            id: days
                            automatic: true
                            zeroText: qsTr("Удалять при закрытии вкладки")
                            suffix: qsTr(" дн.")
                            Layout.preferredWidth: 305
                            to: 365
                        }
                    }
                    Note {
                        text: qsTr("Срок отсчитывается с закрытия вкладки. Неотправленные изменения сохраняются независимо от срока.")
                    }
                }
                PreferencesPage {
                    heading: qsTr("Встроенный просмотрщик")
                    description: qsTr("Параметры для локальных и удалённых файлов, открываемых по F3.")
                    PreferenceSection { title: qsTr("Текст") }
                    CheckBox { id: wrap; objectName: "wrap"; text: qsTr("Переносить длинные строки") }
                    Form {
                        Label { text: qsTr("Размер шрифта") }
                        NumberField {
                            id: fontSize
                            automatic: true
                            zeroText: qsTr("Системный")
                            suffix: qsTr(" пт")
                            to: 48
                        }
                        Label { text: qsTr("Ширина табуляции в пробелах") }
                        NumberField { id: tabWidth; objectName: "tabWidth"; to: 16 }
                    }
                    PreferenceSection { title: qsTr("Изображения") }
                    Form {
                        Label { text: qsTr("Начальный масштаб") }
                        Options { id: scaleMode; model: [qsTr("По размеру окна"), "100%"] }
                    }
                }
            }
        }
        RowLayout {
            spacing: 8
            Button {
                text: qsTr("Сбросить все настройки")
                ToolTip.visible: hovered
                ToolTip.text: qsTr("Вернуть исходные значения во всех разделах. Для применения нажмите «Сохранить».")
                onClicked: root.load(true)
            }
            Item { Layout.fillWidth: true }
            Button {
                id: saveButton
                text: root.saving ? qsTr("Сохранение…") : qsTr("Сохранить")
                onClicked: root.save()
            }
            Button { text: qsTr("Отмена"); onClicked: root.close() }
        }
    }

    Native.FolderDialog {
        id: folderPicker
        onAccepted: local.text = backend.localPath(selectedFolder)
    }
    Native.FileDialog {
        id: filePicker
        property bool program: false
        function selectEditor(value: bool): void {
            program = value;
            open();
        }
        title: program ? qsTr("Выберите исполняемый файл редактора") : qsTr("Выберите приватный ключ")
        onAccepted: {
            const path = backend.localPath(selectedFile);
            if (program)
                editor.editText = '"' + path + '" "{file}"';
            else
                key.text = path;
        }
    }
    Basic.Dialog {
        id: notice
        objectName: "preferencesNotice"
        modal: true
        anchors.centerIn: parent
        width: Math.min(root.width - 60, Math.max(335, noticeText.implicitWidth + 44))
        standardButtons: Basic.Dialog.Ok
        onClosed: if (root.saved) root.close()
        Label { id: noticeText; width: parent.width; textFormat: Text.PlainText; wrapMode: Text.Wrap }
    }
}

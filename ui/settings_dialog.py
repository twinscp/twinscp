"""Application preferences. Changes are committed together on Save."""
from dataclasses import replace
from functools import partial
from ipaddress import IPv6Address

import keyring
from PySide6.QtCore import QProcess, QSize, Qt, QThreadPool, Slot
from PySide6.QtGui import QIcon, QPixmap
from PySide6.QtWidgets import (
    QCheckBox, QComboBox, QDialog, QDialogButtonBox, QFileDialog, QFormLayout,
    QFrame, QHBoxLayout, QLabel, QLineEdit, QListWidget, QListWidgetItem, QMessageBox,
    QPushButton, QScrollArea, QSpinBox, QStackedWidget, QStyle, QVBoxLayout, QWidget,
)

from core.proxy import probe_proxy
from core.native_transport import probe_tunnel
from core.session_store import DEFAULT_PORTS, MAX_CHANNELS, TLS_MODES, default_port
from core.settings import ConnectionDefaults, Settings
from ui.connection_form import AUTH_METHODS, port_field, row, timeout_field
from ui.native_dialogs import native_executable
from ui.native_storage import read_settings, write_settings
from ui.worker import Events, Task

PROXY_SERVICE = "twinscp-proxy"

ICONS = {
    "panels": "M3 4H21V20H3Z M12 4V20 M3 9H21",
    "connect": "M3 3H21V16H3Z M12 16V21 M8 21H16",
    "ssh": "M3 4H21V20H3Z M7 9L10 12L7 15 M13 15H17",
    "proxy": "M9 3H15V9H9Z M12 9V12H5V15 M12 12H19V15 M2 15H8V21H2Z M16 15H22V21H16Z",
    "editor": "M4 15L16 3L21 8L9 20L3 21Z M13 6L18 11",
    "viewer": "M2 12Q12 -3 22 12Q12 27 2 12Z M15 12A3 3 0 1 1 9 12A3 3 0 1 1 15 12Z",
}


def section_icon(name, palette):
    icon = QIcon()
    for mode, color in [(QIcon.Normal, palette.text()), (QIcon.Selected, palette.highlightedText())]:
        svg = (f'<svg xmlns="http://www.w3.org/2000/svg" width="48" height="48" viewBox="0 0 24 24">'
               f'<path d="{ICONS[name]}" stroke="{color.color().name()}" fill="none" stroke-width="1.7" '
               'stroke-linecap="round" stroke-linejoin="round"/></svg>')
        pixmap = QPixmap()
        pixmap.loadFromData(svg.encode(), "SVG")
        icon.addPixmap(pixmap, mode)
    return icon


def load_preferences(path, parent):
    settings = read_settings(path) if native_executable() else Settings.load(path)
    if settings.proxy_remember:
        try:
            password = keyring.get_password(PROXY_SERVICE, settings.proxy_account)
            if password is None:
                raise ValueError("Пароль не найден.")
            settings = replace(settings, proxy_password=password)
        except Exception as exc:
            QMessageBox.warning(parent, "Прокси", f"Введите пароль в настройках прокси.\n{exc}")
    return settings


def combo(items):
    control = QComboBox()
    for value, label in items.items():
        control.addItem(label, value)
    return control


def number(low, high, suffix="", special=""):
    control = QSpinBox()
    control.setRange(low, high)
    control.setSuffix(suffix)
    control.setSpecialValueText(special)
    control.setMinimumWidth(max(96, control.sizeHint().width() + 10))
    return control


def note(text):
    label = QLabel(text)
    label.setWordWrap(True)
    return label


class SettingsDialog(QDialog):
    def __init__(self, settings, path, parent=None):
        super().__init__(parent)
        self.path = path
        self.original = settings
        self.setWindowTitle("TwinSCP — Настройки")
        area = self.screen().availableGeometry()
        self.resize(min(860, area.width() - 50), min(590, area.height() - 75))
        layout = QVBoxLayout(self)
        layout.setContentsMargins(14, 14, 14, 12)
        layout.setSpacing(12)
        body = QHBoxLayout()
        body.setSpacing(18)
        layout.addLayout(body, 1)
        self.nav = QListWidget()
        self.nav.setAccessibleName("Разделы настроек")
        self.nav.setIconSize(QSize(18, 18))
        self.nav.setSpacing(2)
        self.nav.setStyleSheet("QListWidget { outline: none; padding: 3px; border: 1px solid palette(midlight); "
                               "border-radius: 6px; }"
                               "QListWidget::item { padding: 6px 9px; border-radius: 4px; }"
                               "QListWidget::item:hover:!selected { background: palette(alternate-base); }"
                               "QListWidget::item:selected { background: palette(highlight); "
                               "color: palette(highlighted-text); }")
        body.addWidget(self.nav)
        self.pages = QStackedWidget()
        body.addWidget(self.pages, 1)
        self.nav.currentRowChanged.connect(self.pages.setCurrentIndex)
        self.panels_page()
        self.connections_page()
        self.ssh_page()
        self.proxy_page()
        self.editor_page()
        self.viewer_page()
        self.nav.setFixedWidth(max(187, self.nav.sizeHintForColumn(0) + 22))
        self.nav.setCurrentRow(0)
        self.nav.setFocus()

        buttons = QDialogButtonBox(QDialogButtonBox.Save | QDialogButtonBox.Cancel |
                                   QDialogButtonBox.RestoreDefaults)
        buttons.button(QDialogButtonBox.Save).setText("Сохранить")
        buttons.button(QDialogButtonBox.Cancel).setText("Отмена")
        reset = buttons.button(QDialogButtonBox.RestoreDefaults)
        reset.setText("Сбросить все настройки")
        reset.setToolTip("Вернуть исходные значения во всех разделах. Для применения нажмите «Сохранить».")
        reset.clicked.connect(lambda: self.load(Settings()))
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout.addWidget(buttons)
        self.load(settings)

    def page(self, name, icon, title, description):
        item = QListWidgetItem(section_icon(icon, self.nav.palette()), name)
        self.nav.addItem(item)
        scroll = QScrollArea()
        scroll.setFrameShape(QFrame.NoFrame)
        scroll.setWidgetResizable(True)
        widget = QWidget()
        scroll.setWidget(widget)
        scroll.viewport().setAutoFillBackground(False)
        widget.setAutoFillBackground(False)
        self.pages.addWidget(scroll)
        layout = QVBoxLayout(widget)
        layout.setContentsMargins(2, 6, 12, 8)
        layout.setSpacing(8)
        layout.setAlignment(Qt.AlignTop)
        heading = QLabel(title)
        font = heading.font()
        font.setPointSizeF(font.pointSizeF() + 4)
        font.setBold(True)
        heading.setFont(font)
        layout.addWidget(heading)
        layout.addWidget(note(description))
        return layout

    @staticmethod
    def section(layout, title):
        layout.addSpacing(10)
        label = QLabel(title)
        font = label.font()
        font.setBold(True)
        label.setFont(font)
        line = QFrame()
        line.setFixedHeight(1)
        line.setStyleSheet("background-color: palette(mid);")
        header = row(label, line)
        header.setStretch(1, 1)
        layout.addLayout(header)
        form = QFormLayout()
        form.setFieldGrowthPolicy(QFormLayout.AllNonFixedFieldsGrow)
        form.setLabelAlignment(Qt.AlignLeft | Qt.AlignVCenter)
        form.setVerticalSpacing(10)
        form.setHorizontalSpacing(14)
        layout.addLayout(form)
        return form

    def panels_page(self):
        layout = self.page("Панели", "panels", "Файловые панели",
                           "Параметры отображения применяются к обеим панелям во всех вкладках.")
        form = self.section(layout, "Вид и управление")
        self.swap = QCheckBox("Показывать удалённую панель слева")
        self.hidden = QCheckBox("Показывать скрытые файлы при запуске")
        self.hidden.setToolTip("Ctrl+H переключает видимость до конца текущего запуска.")
        self.action = combo({"edit": "Редактировать (F4)", "view": "Просмотр (F3)"})
        self.size_format = combo({False: "Кратко (KB, MB, GB)", True: "В байтах"})
        form.addRow(self.swap)
        form.addRow(self.hidden)
        form.addRow("Двойной клик по файлу", self.action)
        form.addRow("Размер файлов", self.size_format)
        form = self.section(layout, "Сортировка")
        self.natural = QCheckBox("Учитывать числа в именах (file2 перед file10)")
        self.folders = QCheckBox("Всегда сортировать папки по имени")
        form.addRow(self.natural)
        form.addRow(self.folders)

    def path_field(self, hint, *, folder=False):
        control = QLineEdit(placeholderText=hint)
        action = control.addAction(self.style().standardIcon(QStyle.SP_DirOpenIcon),
                                   QLineEdit.TrailingPosition)
        action.setToolTip("Выбрать каталог" if folder else "Выбрать файл")

        def browse():
            path = (QFileDialog.getExistingDirectory(self) if folder
                    else QFileDialog.getOpenFileName(self, "Выберите приватный ключ")[0])
            if path:
                control.setText(path)

        action.triggered.connect(browse)
        return control

    def connections_page(self):
        layout = self.page("Подключения", "connect", "Новые подключения",
                           "Эти значения подставляются при создании сессии. Сохранённые и импортированные "
                           "сессии останутся без изменений.")
        form = self.section(layout, "Параметры по умолчанию")
        self.protocol = combo({p: p for p in DEFAULT_PORTS})
        self.tls = combo(TLS_MODES)
        self.port = number(0, 65535)
        self.port.setToolTip("Ноль возвращает стандартный порт выбранного протокола.")
        self.user = QLineEdit(placeholderText="Не задан")
        form.addRow("Протокол", self.protocol)
        form.addRow("Режим TLS", self.tls)
        form.addRow("Порт", self.port)
        form.addRow("Пользователь", self.user)

        def ports():
            protocol = self.protocol.currentData()
            form.setRowVisible(self.tls, protocol == "FTPS")
            port = default_port(protocol, self.tls.currentData())
            self.port.setSpecialValueText(f"Стандартный ({port})")
            self.port.setMinimumWidth(self.port.sizeHint().width() + 15)

        self.update_port = ports
        self.protocol.currentIndexChanged.connect(ports)
        self.tls.currentIndexChanged.connect(ports)
        paths = self.section(layout, "Начальные каталоги")
        self.local = self.path_field("Домашний каталог", folder=True)
        self.remote = QLineEdit(placeholderText="Домашний каталог на сервере")
        paths.addRow("Локальный", self.local)
        paths.addRow("Удалённый", self.remote)
        self.remember_folders = QCheckBox("Запоминать последние открытые каталоги")
        paths.addRow("", self.remember_folders)
        params = self.section(layout, "Соединение")
        self.channels = number(1, MAX_CHANNELS)
        self.timeout = timeout_field()
        params.addRow("Лимит каналов или соединений", self.channels)
        params.addRow("Тайм-аут", self.timeout)
        params.addRow(note("SFTP и SCP используют каналы одного SSH-соединения. Для FTP и FTPS лимит "
                           "задаёт число одновременных подключений на вкладку."))

    def ssh_page(self):
        layout = self.page("SFTP, SCP и SSH", "ssh", "SFTP, SCP и SSH",
                           "Значения по умолчанию для новых сессий SFTP и SCP. Пароли и фразы ключей "
                           "задаются в менеджере сессий.")
        auth = self.section(layout, "Аутентификация")
        self.auth = combo(AUTH_METHODS)
        self.key = self.path_field("Выбрать при создании сессии")
        self.config = QCheckBox("Использовать ~/.ssh/config")
        auth.addRow("Способ входа", self.auth)
        auth.addRow("Приватный ключ", self.key)
        auth.addRow(self.config)

        def mode():
            agent = self.auth.currentData() == "agent"
            auth.setRowVisible(self.key, self.auth.currentData() == "key")
            self.config.setEnabled(not agent)
            if agent:
                self.config.setChecked(True)

        self.auth.currentIndexChanged.connect(mode)
        self.update_auth = mode
        security = self.section(layout, "Ключи серверов")
        self.strict = QCheckBox("Принимать только известные ключи серверов")
        self.remember_host = QCheckBox("Сохранять подтверждённые ключи с хешированием имён")
        self.strict.toggled.connect(self.remember_host.setDisabled)
        security.addRow(self.strict)
        security.addRow(self.remember_host)
        alive = self.section(layout, "Поддержание соединения")
        self.keepalive = number(0, 86400, " с", "Отключено")
        alive.addRow("Интервал keep-alive", self.keepalive)

    def proxy_page(self):
        self.proxy_index = self.pages.count()
        layout = self.page("Прокси", "proxy", "Глобальный прокси",
                           "Чтобы применить эти настройки, включите «Использовать системный прокси» "
                           "в разделе «HTTP/SOCKS-прокси» нужной сессии.")
        form = self.section(layout, "Сервер")
        self.proxy = combo({"": "Без прокси", "HTTP": "HTTP CONNECT", "SOCKS4": "SOCKS4", "SOCKS5": "SOCKS5"})
        self.proxy_host = QLineEdit(placeholderText="proxy.example.org")
        self.proxy_port = port_field()
        form.addRow("Тип прокси", self.proxy)
        form.addRow("Хост", row(self.proxy_host, QLabel("Порт"), self.proxy_port))
        auth = self.section(layout, "Аутентификация")
        self.proxy_user = QLineEdit(placeholderText="Необязательно")
        self.proxy_password = QLineEdit(echoMode=QLineEdit.Password)
        self.proxy_password.setClearButtonEnabled(True)
        self.remember = QCheckBox("Сохранить пароль в системном хранилище")
        self.proxy_password.textChanged.connect(self.password_changed)
        auth.addRow("Пользователь", self.proxy_user)
        auth.addRow("Пароль", self.proxy_password)
        auth.addRow(self.remember)
        auth.addRow(note("Без сохранения пароль доступен до выхода из TwinSCP. SOCKS4 "
                         "использует только имя пользователя."))
        check = self.section(layout, "Проверка через прокси")
        self.test_host = QLineEdit("example.com")
        self.test_host.setPlaceholderText("Имя хоста или IP-адрес")
        self.test_host.setToolTip("Сервер, к которому прокси должен открыть TCP-соединение")
        self.test_port = port_field()
        self.test_port.setValue(443)
        check.addRow("Целевой хост", row(self.test_host, QLabel("Порт"), self.test_port))
        self.test_proxy = QPushButton("Проверить подключение")
        self.test_proxy.setAutoDefault(False)
        self.test_proxy.setToolTip("Открыть туннель с текущими параметрами без сохранения настроек")
        self.test_proxy.clicked.connect(self.start_proxy_test)
        self.test_result = note("")
        self.test_result.setTextFormat(Qt.PlainText)
        self.test_result.setTextInteractionFlags(Qt.TextSelectableByMouse)
        result_row = row(self.test_proxy, self.test_result)
        result_row.setStretch(1, 1)
        check.addRow(result_row)
        self.probe = None
        self.probe_changed = False
        self.proxy.currentIndexChanged.connect(self.update_proxy)
        for signal in (self.proxy_host.textChanged, self.proxy_port.valueChanged):
            signal.connect(self.clear_password)
        for signal in (self.proxy.currentIndexChanged, self.proxy_host.textChanged, self.proxy_port.valueChanged,
                       self.proxy_user.textChanged, self.proxy_password.textChanged,
                       self.test_host.textChanged, self.test_port.valueChanged):
            signal.connect(self.reset_proxy_result)

    def reset_proxy_result(self):
        self.probe_changed = True
        self.test_result.clear()
        self.test_proxy.setEnabled(bool(self.proxy.currentData()) and self.probe is None)

    def valid_proxy(self):
        if self.proxy.currentData() and not self.proxy_host.text().strip():
            self.nav.setCurrentRow(self.proxy_index)
            self.proxy_host.setFocus()
            QMessageBox.warning(self, "Прокси", "Укажите хост прокси.")
            return False
        if self.proxy_password.text() and not self.proxy_user.text().strip():
            self.nav.setCurrentRow(self.proxy_index)
            self.proxy_user.setFocus()
            QMessageBox.warning(self, "Прокси", "Для входа по паролю укажите имя пользователя.")
            return False
        return True

    def start_proxy_test(self):
        if self.probe is not None or not self.proxy.currentData() or not self.valid_proxy():
            return
        host = self.test_host.text().strip()
        try:
            if ":" in host:
                host = str(IPv6Address(host.removeprefix("[").removesuffix("]")))
            elif not host or any(c.isspace() or c in "/@?#[]" for c in host):
                raise ValueError
        except ValueError:
            self.test_host.setFocus()
            self.test_result.setText("Укажите имя хоста или IP-адрес без схемы и порта.")
            return
        probe = partial(probe_tunnel, native_executable()) if native_executable() else probe_proxy
        work = partial(probe, self.values(), host, self.test_port.value())
        self.test_proxy.setEnabled(False)
        self.test_proxy.setText("Проверка…")
        self.test_result.clear()
        self.probe_changed = False
        # The task owns the signal source even if the dialog is closed mid-request.
        self.probe = Events()
        self.probe.done.connect(self.proxy_test_finished, Qt.QueuedConnection)
        QThreadPool.globalInstance().start(Task(work, self.probe))

    @Slot(object, object)
    def proxy_test_finished(self, elapsed, error):
        self.probe = None
        self.test_proxy.setText("Проверить подключение")
        self.test_proxy.setEnabled(bool(self.proxy.currentData()))
        if self.probe_changed:
            return
        if error is not None:
            self.test_result.setText(f"Ошибка подключения. {str(error) or type(error).__name__}")
        else:
            self.test_result.setText(f"Туннель открыт за {elapsed} мс.")

    def clear_password(self):
        self.proxy_password.clear()
        self.remember.setChecked(False)

    def password_changed(self, value):
        if not value:
            self.remember.setChecked(False)

    def update_proxy(self):
        kind = self.proxy.currentData()
        self.clear_password()
        for control in (self.proxy_host, self.proxy_port, self.proxy_user, self.test_host, self.test_port):
            control.setEnabled(bool(kind))
        self.reset_proxy_result()
        for control in (self.proxy_password, self.remember):
            control.setEnabled(kind in ("HTTP", "SOCKS5"))
        if self.proxy_port.value() in (1, 8080, 1080):
            self.proxy_port.setValue(8080 if kind == "HTTP" else 1080)

    def editor_page(self):
        self.editor_index = self.pages.count()
        layout = self.page("Редактор", "editor", "Внешний редактор",
                           "Команда применяется при следующем открытии файла по F4.")
        form = self.section(layout, "Запуск")
        self.editor = QComboBox()
        self.editor.setEditable(True)
        self.editor.setInsertPolicy(QComboBox.NoInsert)
        self.editor.addItems(['code "{file}"', 'gedit "{file}"', 'gnome-text-editor "{file}"',
                              'kate "{file}"', 'notepad.exe "{file}"'])
        self.editor.lineEdit().setPlaceholderText("Автоматически")
        self.editor.lineEdit().setClearButtonEnabled(True)
        browse = QPushButton("Обзор…")
        browse.clicked.connect(self.browse)
        line = row(self.editor, browse)
        line.setStretch(0, 1)
        form.addRow("Команда", line)
        form.addRow(note("Вместо {file} подставится путь к файлу. Оставьте поле пустым для "
                         "автоматического выбора редактора."))
        copies = self.section(layout, "Удалённые файлы")
        self.upload = QCheckBox("Автоматически загружать изменения при сохранении")
        copies.addRow(self.upload)
        self.manual = note("Кнопка «Загрузить изменения» в строке состояния отправит "
                           "сохранённые изменения текущей вкладки.")
        self.upload.toggled.connect(self.manual.setHidden)
        copies.addRow(self.manual)
        self.days = number(0, 365, " дн.", "Удалять при закрытии вкладки")
        copies.addRow("Хранить рабочие копии", self.days)
        copies.addRow(note("Срок отсчитывается с закрытия вкладки. Неотправленные изменения "
                           "сохраняются независимо от срока."))

    def viewer_page(self):
        layout = self.page("Просмотр", "viewer", "Встроенный просмотрщик",
                           "Параметры для локальных и удалённых файлов, открываемых по F3.")
        text = self.section(layout, "Текст")
        self.wrap = QCheckBox("Переносить длинные строки")
        self.font_size = number(0, 48, " пт", "Системный")
        self.tab_width = number(1, 16)
        text.addRow(self.wrap)
        text.addRow("Размер шрифта", self.font_size)
        text.addRow("Ширина табуляции в пробелах", self.tab_width)
        image = self.section(layout, "Изображения")
        self.scale = combo({True: "По размеру окна", False: "100%"})
        image.addRow("Начальный масштаб", self.scale)

    def load(self, settings):
        d = settings.defaults
        for control, value in [(self.protocol, d.protocol), (self.tls, d.tls_mode),
                               (self.auth, d.auth), (self.proxy, settings.proxy),
                               (self.action, settings.double_click), (self.scale, settings.fit_image),
                               (self.size_format, settings.size_in_bytes)]:
            control.setCurrentIndex(control.findData(value))
        self.update_port()
        self.update_proxy()
        for control, value in [(self.port, d.port), (self.timeout, d.timeout),
                               (self.channels, d.max_channels), (self.keepalive, d.keepalive),
                               (self.proxy_port, settings.proxy_port), (self.days, settings.retention_days),
                               (self.font_size, settings.font_size), (self.tab_width, settings.tab_width)]:
            control.setValue(value)
        for control, value in [(self.user, d.user), (self.key, d.key), (self.local, d.local),
                               (self.remote, d.remote), (self.proxy_host, settings.proxy_host),
                               (self.proxy_user, settings.proxy_user), (self.proxy_password, settings.proxy_password)]:
            control.setText(value)
        for control, value in [(self.swap, settings.swap_panels), (self.hidden, settings.show_hidden),
                               (self.natural, settings.natural_sort), (self.folders, settings.folders_by_name),
                               (self.upload, settings.auto_upload), (self.wrap, settings.wrap_text),
                               (self.remember_folders, d.remember_folders),
                               (self.config, d.use_config), (self.strict, d.strict),
                               (self.remember_host, d.remember_host), (self.remember, settings.proxy_remember)]:
            control.setChecked(value)
        self.update_auth()
        self.editor.setEditText(settings.editor)
        self.manual.setHidden(settings.auto_upload)

    def browse(self):
        path, _ = QFileDialog.getOpenFileName(self, "Выберите исполняемый файл редактора")
        if path:
            self.editor.setEditText(f'"{path}" "{{file}}"')

    def values(self):
        defaults = ConnectionDefaults(
            protocol=self.protocol.currentData(), tls_mode=self.tls.currentData(), port=self.port.value(),
            user=self.user.text().strip(), local=self.local.text().strip(), remote=self.remote.text().strip(),
            remember_folders=self.remember_folders.isChecked(),
            max_channels=self.channels.value(), timeout=self.timeout.value(), auth=self.auth.currentData(),
            key=self.key.text().strip() if self.auth.currentData() == "key" else "",
            use_config=self.config.isChecked(), keepalive=self.keepalive.value(),
            strict=self.strict.isChecked(), remember_host=self.remember_host.isChecked())
        password = self.proxy_password.text() if self.proxy_password.isEnabled() else ""
        return Settings(
            editor=self.editor.currentText().strip(), double_click=self.action.currentData(),
            auto_upload=self.upload.isChecked(), retention_days=self.days.value(), defaults=defaults,
            proxy=self.proxy.currentData(), proxy_host=self.proxy_host.text().strip(),
            proxy_port=self.proxy_port.value(), proxy_user=self.proxy_user.text().strip(),
            proxy_password=password, proxy_remember=self.remember.isChecked(),
            show_hidden=self.hidden.isChecked(), natural_sort=self.natural.isChecked(),
            folders_by_name=self.folders.isChecked(), size_in_bytes=self.size_format.currentData(),
            swap_panels=self.swap.isChecked(), wrap_text=self.wrap.isChecked(),
            font_size=self.font_size.value(), tab_width=self.tab_width.value(), fit_image=self.scale.currentData())

    def accept(self):
        command = self.editor.currentText().strip()
        args = QProcess.splitCommand(command)
        if command and (not args or not args[0] or "{file}" in args[0]):
            self.nav.setCurrentRow(self.editor_index)
            self.editor.setFocus()
            QMessageBox.warning(self, "Редактор", "Сначала укажите исполняемый файл редактора.")
            return
        if not self.valid_proxy():
            return
        old = self.original
        settings = self.values()
        if settings.proxy_remember and not settings.proxy_password and (
                not old.proxy_remember or old.proxy_account != settings.proxy_account):
            self.nav.setCurrentRow(self.proxy_index)
            self.proxy_password.setFocus()
            QMessageBox.warning(self, "Прокси", "Введите пароль или снимите флажок сохранения.")
            return
        update_secret = (settings.proxy_remember and bool(settings.proxy_password) and
                         (not old.proxy_remember or old.proxy_account != settings.proxy_account
                          or old.proxy_password != settings.proxy_password))
        if update_secret:
            try:
                keyring.set_password(PROXY_SERVICE, settings.proxy_account, settings.proxy_password)
            except Exception as exc:
                self.nav.setCurrentRow(self.proxy_index)
                QMessageBox.warning(self, "Системное хранилище", str(exc))
                return
        try:
            if native_executable():
                write_settings(self.path, settings)
            else:
                settings.save(self.path)
        except (ValueError, OSError) as exc:
            if update_secret:
                try:
                    if old.proxy_remember and old.proxy_account == settings.proxy_account and old.proxy_password:
                        keyring.set_password(PROXY_SERVICE, old.proxy_account, old.proxy_password)
                    else:
                        keyring.delete_password(PROXY_SERVICE, settings.proxy_account)
                except Exception as rollback:
                    QMessageBox.warning(self, "Системное хранилище", str(rollback))
            QMessageBox.warning(self, "Ошибка сохранения settings.json", str(exc))
            return
        if old.proxy_remember and (not settings.proxy_remember or old.proxy_account != settings.proxy_account):
            try:
                keyring.delete_password(PROXY_SERVICE, old.proxy_account)
            except Exception as exc:
                QMessageBox.warning(self, "Системное хранилище",
                                    f"Не удалось удалить прежний пароль прокси.\n{exc}")
        self.settings = settings
        super().accept()

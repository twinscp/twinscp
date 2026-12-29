from PySide6.QtCore import Qt
from PySide6.QtWidgets import (
    QCheckBox, QComboBox, QFileDialog, QFormLayout, QFrame, QHBoxLayout, QLabel,
    QLineEdit, QPushButton, QSpinBox, QStyle, QToolButton, QVBoxLayout, QWidget,
)

from core.session_store import DEFAULT_PORTS, MAX_CHANNELS, PROXY_TYPES, TLS_MODES, default_port

AUTH_METHODS = {"password": "Пароль", "key": "Приватный ключ OpenSSH",
                "agent": "Конфигурация OpenSSH и SSH-агент"}


def timeout_field():
    number = QSpinBox()
    number.setRange(0, 600)
    number.setSpecialValueText("Автоматически")
    number.setSuffix(" с")
    number.setToolTip("Время ожидания подключения и ответа сервера. По умолчанию от 12 до 30 секунд.")
    return number


def row(*controls):
    line = QHBoxLayout()
    line.setSpacing(9)
    for control in controls:
        line.addWidget(control, 1 if isinstance(control, QLineEdit) else 0)
    return line


def port_field():
    number = QSpinBox()
    number.setRange(1, 65535)
    number.setFixedWidth(max(84, number.fontMetrics().horizontalAdvance("00000") + 44))
    return number


class ConnectionForm(QWidget):
    def __init__(self):
        super().__init__()
        self.fields = {}
        self.reveal = []
        self.saved = {}
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 6, 0)
        layout.setSpacing(10)
        form = QFormLayout()
        form.setFieldGrowthPolicy(QFormLayout.AllNonFixedFieldsGrow)
        form.setLabelAlignment(Qt.AlignLeft | Qt.AlignVCenter)
        form.setHorizontalSpacing(14)
        form.setVerticalSpacing(8)
        layout.addLayout(form)
        self.form = form

        def edit(key, hint=""):
            field = self.fields[key] = QLineEdit(placeholderText=hint)
            if key in ("local", "key", "ca_file"):
                action = field.addAction(self.style().standardIcon(QStyle.SP_DirOpenIcon),
                                         QLineEdit.TrailingPosition)
                action.setToolTip({"local": "Выбрать каталог", "key": "Выбрать ключ",
                                   "ca_file": "Выбрать сертификат CA"}[key])
                action.triggered.connect(lambda: self.browse(key))
            return field

        def secret(key, label):
            field = edit(key)
            field.setEchoMode(QLineEdit.Password)
            show = QPushButton("Показать")
            show.setAutoDefault(False)
            show.setCheckable(True)
            self.reveal.append(show)

            def toggle(on):
                field.setEchoMode(QLineEdit.Normal if on else QLineEdit.Password)
                show.setText("Скрыть" if on else "Показать")

            show.toggled.connect(toggle)
            check = self.saved[key] = QCheckBox("Сохранить")
            check.setToolTip("Сохранить в системном хранилище при сохранении сессии")
            controls = row(field, show, check)
            form.addRow(label, controls)
            return controls

        self.folder = QComboBox()
        self.folder.setSizeAdjustPolicy(QComboBox.AdjustToMinimumContentsLengthWithIcon)
        form.addRow("Название", edit("name", "По умолчанию — имя хоста"))
        form.addRow("Папка", self.folder)
        self.protocol = QComboBox()
        self.protocol.addItems(list(DEFAULT_PORTS))
        form.addRow("Протокол", self.protocol)
        self.tls_mode = QComboBox()
        for value, label in TLS_MODES.items():
            self.tls_mode.addItem(label, value)
        form.addRow("Режим TLS", self.tls_mode)
        form.addRow("Сертификат CA", edit("ca_file", "Системные центры доверия или дополнительный PEM"))
        self.ftp_warning = QLabel("FTP передаёт пароль и файлы без шифрования.")
        self.ftp_warning.setWordWrap(True)
        form.addRow("", self.ftp_warning)
        host = edit("host", "example.org")
        self.port = port_field()
        self.previous_port = DEFAULT_PORTS["SFTP"]
        self.port.setValue(self.previous_port)
        form.addRow("Хост", row(host, QLabel("Порт"), self.port))
        form.addRow("Пользователь", edit("user"))
        self.auth = QComboBox()
        for value, title in AUTH_METHODS.items():
            self.auth.addItem(title, value)
        form.addRow("Аутентификация", self.auth)
        self.password_row = secret("password", "Пароль")
        form.addRow("Приватный ключ", edit("key", "Путь к файлу ключа"))
        self.phrase_row = secret("passphrase", "Фраза ключа")
        self.config = QCheckBox("Использовать ~/.ssh/config")
        form.addRow("", self.config)
        self.test = QPushButton("Проверить подключение")
        self.test.setAutoDefault(False)
        test_line = row(self.test)
        test_line.addStretch()
        form.addRow("", test_line)
        form.addRow("Локальный каталог", edit("local", "Домашний каталог"))
        form.addRow("Удалённый каталог", edit("remote", "Домашний каталог на сервере"))
        self.remember_folders = QCheckBox("Запоминать последние открытые каталоги")
        self.remember_folders.setToolTip(
            "Если снять галочку и сохранить сессию, история очистится. При входе откроются каталоги, указанные выше.")
        form.addRow("", self.remember_folders)

        params = self.section(layout, "Параметры подключения")
        self.channels = QSpinBox()
        self.channels.setRange(1, MAX_CHANNELS)
        self.channels.setFixedWidth(max(84, self.channels.sizeHint().width()))
        self.params = params
        self.limit_label = QLabel()
        params.addRow(self.limit_label, self.channels)
        self.timeout = timeout_field()
        params.addRow("Тайм-аут", self.timeout)
        self.alive = QCheckBox("Отправлять keep-alive каждые")
        self.interval = QSpinBox()
        self.interval.setRange(1, 86400)
        self.interval.setSuffix(" с")
        self.alive.toggled.connect(self.interval.setEnabled)
        alive_line = row(self.alive, self.interval)
        self.alive_line = alive_line
        alive_line.addStretch()
        params.addRow(alive_line)
        self.strict = QCheckBox("Принимать только известные ключи серверов")
        self.remember_host = QCheckBox("Сохранять подтверждённые ключи с хешированием имён хостов")
        self.strict.toggled.connect(self.remember_host.setDisabled)
        params.addRow(self.strict)
        params.addRow(self.remember_host)

        self.proxy_section = QWidget()
        proxy_layout = QVBoxLayout(self.proxy_section)
        proxy_layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.proxy_section)
        proxy_form = self.section(proxy_layout, "HTTP/SOCKS-прокси")
        self.proxy_form = proxy_form
        self.use_global_proxy = QCheckBox("Использовать системный прокси")
        self.use_global_proxy.setToolTip("Использовать глобальный прокси из настроек TwinSCP")
        self.global_proxy_settings = QPushButton("Настройки глобального прокси…")
        self.global_proxy_settings.setAutoDefault(False)
        proxy_form.addRow(row(self.use_global_proxy, self.global_proxy_settings))
        self.global_proxy_status = QLabel()
        self.global_proxy_status.setTextFormat(Qt.PlainText)
        self.global_proxy_status.setWordWrap(True)
        proxy_form.addRow(self.global_proxy_status)
        self.proxy = QComboBox()
        self.proxy.setSizeAdjustPolicy(QComboBox.AdjustToMinimumContentsLengthWithIcon)
        self.proxy.addItem("Без прокси", "direct")
        for kind in PROXY_TYPES:
            self.proxy.addItem(kind, kind)
        proxy_form.addRow("Прокси", self.proxy)
        self.proxy_port = port_field()
        self.proxy_details = QWidget()
        details = QFormLayout(self.proxy_details)
        details.setContentsMargins(0, 0, 0, 0)
        details.addRow("Хост", row(edit("proxy_host"), QLabel("Порт"), self.proxy_port))
        details.addRow("Пользователь", edit("proxy_user"))
        edit("proxy_password", "Только в памяти").setEchoMode(QLineEdit.Password)
        details.addRow("Пароль", self.fields["proxy_password"])
        proxy_form.addRow(self.proxy_details)
        self.use_global_proxy.toggled.connect(self.update_proxy_mode)
        self.update_proxy_mode()
        self.proxy.currentIndexChanged.connect(self.update_proxy)
        self.proxy.currentIndexChanged.connect(self.fields["proxy_password"].clear)
        self.fields["proxy_host"].textEdited.connect(self.fields["proxy_password"].clear)
        self.proxy_port.valueChanged.connect(self.fields["proxy_password"].clear)
        self.auth.currentIndexChanged.connect(self.update_auth)
        self.protocol.currentTextChanged.connect(self.update_protocol)
        self.tls_mode.currentIndexChanged.connect(self.update_port)
        self.update_protocol("SFTP")
        layout.addStretch()

    def update_port(self):
        port = default_port(self.protocol.currentText(), self.tls_mode.currentData())
        if self.port.value() == self.previous_port:
            self.port.setValue(port)
        self.previous_port = port

    def update_protocol(self, protocol):
        ftp = protocol in ("FTP", "FTPS")
        self.update_port()
        self.fields["password"].clear()
        self.saved["password"].setChecked(False)
        self.fields["user"].setPlaceholderText("anonymous" if ftp else "")
        self.form.setRowVisible(self.ftp_warning, protocol == "FTP")
        self.form.setRowVisible(self.tls_mode, protocol == "FTPS")
        self.form.setRowVisible(self.fields["ca_file"], protocol == "FTPS")
        self.form.setRowVisible(self.auth, not ftp)
        self.form.setRowVisible(self.config, not ftp)
        self.update_auth()
        self.limit_label.setText(f"Максимум {protocol}-соединений" if ftp else f"Максимум {protocol}-каналов")
        self.channels.setToolTip("Для параллельных операций FTP открывает отдельные соединения."
                                 if ftp else "Каналы открываются по мере необходимости в одном SSH-соединении.")
        for control in (self.alive_line, self.strict, self.remember_host):
            self.params.setRowVisible(control, not ftp)

    def section(self, layout, title):
        toggle = QToolButton()
        toggle.setObjectName("connectionSection")
        toggle.setText(title)
        toggle.setToolButtonStyle(Qt.ToolButtonTextBesideIcon)
        toggle.setCheckable(True)
        toggle.setAutoRaise(True)
        toggle.setArrowType(Qt.RightArrow)
        line = QFrame()
        line.setFrameShape(QFrame.HLine)
        header = row(toggle, line)
        header.setStretch(1, 1)
        layout.addLayout(header)
        content = QWidget()
        content.hide()
        toggle.toggled.connect(content.setVisible)
        toggle.toggled.connect(lambda on: toggle.setArrowType(Qt.DownArrow if on else Qt.RightArrow))
        layout.addWidget(content)
        form = QFormLayout(content)
        form.setContentsMargins(24, 0, 0, 4)
        return form

    def browse(self, key):
        if key == "local":
            path = QFileDialog.getExistingDirectory(self)
        elif key == "ca_file":
            path = QFileDialog.getOpenFileName(self, "Сертификат CA в формате PEM", "",
                                               "PEM (*.pem *.crt *.cer);;Все (*)")[0]
        else:
            path = QFileDialog.getOpenFileName(self, "Выберите ключ OpenSSH")[0]
        if path:
            self.fields[key].setText(path)

    def update_proxy_mode(self):
        inherited = self.use_global_proxy.isChecked()
        self.global_proxy_status.setVisible(inherited)
        self.proxy_form.setRowVisible(self.proxy, not inherited)
        self.proxy_details.setVisible(not inherited and self.proxy.currentData() in PROXY_TYPES)

    def update_proxy(self):
        kind = self.proxy.currentData()
        self.update_proxy_mode()
        self.fields["proxy_password"].setEnabled(kind != "SOCKS4")
        self.proxy_port.setValue(8080 if kind == "HTTP" else 1080)

    def show_global_proxy(self, settings):
        label = (f"{settings.proxy} · {settings.proxy_host}:{settings.proxy_port}" if settings.proxy
                 else "прокси отключён, подключение напрямую")
        self.global_proxy_status.setText("В настройках TwinSCP — " + label)

    def update_auth(self):
        mode = "password" if self.protocol.currentText() in ("FTP", "FTPS") else self.auth.currentData()
        self.form.setRowVisible(self.password_row, mode == "password")
        self.form.setRowVisible(self.fields["key"], mode == "key")
        self.form.setRowVisible(self.phrase_row, mode == "key")
        if mode == "agent":
            if self.config.isEnabled():
                self.previous_config = self.config.isChecked()
            self.config.setChecked(True)
        elif not self.config.isEnabled():
            self.config.setChecked(self.previous_config)
        self.config.setEnabled(mode != "agent")
        for button in self.reveal:
            button.setChecked(False)

    def load(self, session, defaults=None):
        self.protocol.setCurrentText(session.protocol)
        self.tls_mode.setCurrentIndex(self.tls_mode.findData(session.tls_mode))
        for key, field in self.fields.items():
            field.setText(getattr(session, key))
        self.folder.setCurrentIndex(self.folder.findData(session.folder))
        self.port.setValue(session.port)
        self.config.setEnabled(True)
        self.config.setChecked(session.use_config)
        self.remember_folders.setChecked(session.remember_folders)
        auth = session.auth
        if defaults and session.protocol in ("FTP", "FTPS"):
            # Retain the SSH template if a new FTP profile is switched to SFTP.
            auth = defaults.auth
            self.fields["key"].setText(defaults.key)
        self.auth.setCurrentIndex(self.auth.findData(auth))
        self.update_auth()
        for key, checkbox in self.saved.items():
            checkbox.setChecked(session.remember and
                                key == ("password" if session.auth == "password" else "passphrase"))
        self.channels.setValue(session.max_channels)
        self.timeout.setValue(session.timeout)
        self.alive.setChecked(bool(session.keepalive))
        self.interval.setValue(session.keepalive or 30)
        self.interval.setEnabled(self.alive.isChecked())
        self.strict.setChecked(session.strict)
        self.remember_host.setChecked(session.remember_host)
        self.use_global_proxy.setChecked(session.proxy == "")
        self.proxy.setCurrentIndex(self.proxy.findData(session.proxy or "direct"))
        self.update_proxy()
        self.proxy_port.setValue(session.proxy_port)
        self.fields["proxy_password"].setText(session.proxy_password)

    def values(self, *, validate=True):
        protocol = self.protocol.currentText()
        ftp = protocol in ("FTP", "FTPS")
        mode = "password" if ftp else self.auth.currentData()
        proxy = "" if self.use_global_proxy.isChecked() else self.proxy.currentData()
        values = {k: e.text() if k in ("password", "passphrase", "proxy_password")
                  else e.text().strip() for k, e in self.fields.items()}
        if protocol != "FTPS":
            values["ca_file"] = ""
        if mode != "key":
            values["key"] = values["passphrase"] = ""
        if mode != "password":
            values["password"] = ""
        if proxy not in PROXY_TYPES:
            values["proxy_host"] = values["proxy_user"] = ""
        if proxy not in PROXY_TYPES or proxy == "SOCKS4":
            values["proxy_password"] = ""
        if validate and not values["host"]:
            raise ValueError("Укажите хост.")
        if validate and mode == "key" and not values["key"]:
            raise ValueError("Укажите файл приватного ключа.")
        if validate and proxy in PROXY_TYPES and not values["proxy_host"]:
            raise ValueError("Укажите хост прокси в разделе HTTP/SOCKS.")
        secret = "password" if mode == "password" else "passphrase"
        values["name"] = values["name"] or values["host"]
        return dict(values, protocol=protocol, auth=mode, port=self.port.value(), folder=self.folder.currentData(),
                    tls_mode=self.tls_mode.currentData() if protocol == "FTPS" else "explicit",
                    remember=bool(values[secret] and self.saved[secret].isChecked()),
                    use_config=self.config.isChecked(), strict=self.strict.isChecked(),
                    remember_host=self.remember_host.isChecked(),
                    remember_folders=self.remember_folders.isChecked(),
                    max_channels=self.channels.value(), timeout=self.timeout.value(),
                    keepalive=self.interval.value() if self.alive.isChecked() else 0,
                    proxy=proxy, proxy_port=self.proxy_port.value())

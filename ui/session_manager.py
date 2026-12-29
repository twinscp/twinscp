from dataclasses import replace
from uuid import uuid4

import keyring
from PySide6.QtCore import QThreadPool, Signal
from PySide6.QtGui import QShortcut
from PySide6.QtWidgets import (
    QScrollArea, QFrame, QDialog, QDialogButtonBox, QFileDialog, QFormLayout, QHBoxLayout,
    QInputDialog, QLabel, QLineEdit, QMessageBox, QPushButton,
    QStyle, QTreeWidget, QTreeWidgetItem, QVBoxLayout,
)

from core.client import create_client
from core.session_store import Session, read_ini
from core.sftp_client import UnknownHost
from ui.connection_form import ConnectionForm
from ui.native_dialogs import open_native
from ui.settings_dialog import load_preferences
from ui.worker import Events, Task


def confirm_host(parent, client, error):
    scope = ("Сохранить ключ в known_hosts TwinSCP?" if client.session.remember_host
             else "Доверять для этого подключения?")
    if QMessageBox.question(parent, "Неизвестный ключ сервера",
                            f"{error}\n\nСверьте отпечаток ключа. {scope}",
                            QMessageBox.Yes | QMessageBox.No, QMessageBox.No) != QMessageBox.Yes:
        return False
    try:
        client.trust(error)
        return True
    except OSError as exc:
        QMessageBox.warning(parent, "Ошибка сохранения ключа", str(exc))
        return False


class SessionManager(QDialog):
    settings_requested = Signal()

    def __init__(self, store, parent=None, *, settings=None):
        super().__init__(parent)
        self.store = store
        self.settings = settings or load_preferences(store.path.with_name("settings.json"), self)
        self.setWindowTitle("TwinSCP — Менеджер сессий")
        self.resize(970, min(630, self.screen().availableGeometry().height() - 70))
        layout = QHBoxLayout(self)
        left = QVBoxLayout()
        right = QVBoxLayout()
        layout.addLayout(left, 2)
        layout.addSpacing(12)
        layout.addLayout(right, 4)

        def button(title, slot):
            b = QPushButton(title)
            b.setAutoDefault(False)
            b.clicked.connect(slot)
            return b

        self.search = QLineEdit(placeholderText="Поиск по имени")
        self.search.setClearButtonEnabled(True)
        self.search.textChanged.connect(self.filter)
        left.addWidget(self.search)
        self.tree = QTreeWidget(headerHidden=True)
        self.tree.currentItemChanged.connect(self.select)
        self.tree.itemDoubleClicked.connect(lambda item, _: self.login() if item.sid else None)
        left.addWidget(self.tree)
        row = QHBoxLayout()
        left.addLayout(row)
        row.addWidget(button("+ Сессия", self.new))
        row.addWidget(button("+ Папка", lambda: self.folder_action(False)))
        self.rename = button("Переименовать", lambda: self.folder_action(True))
        row.addWidget(self.rename)
        left.addWidget(button("Импорт из WinSCP.ini…", self.import_ini))
        left.addWidget(button("Настройки приложения…", self.settings_requested.emit))
        QShortcut("Ctrl+,", self).activated.connect(self.settings_requested.emit)

        self.editor = ConnectionForm()
        self.editor.show_global_proxy(self.settings)
        self.fields = self.editor.fields
        self.folder = self.editor.folder
        self.port = self.editor.port
        self.scroll = QScrollArea()
        self.scroll.setFrameShape(QFrame.NoFrame)
        self.scroll.setWidgetResizable(True)
        self.scroll.setWidget(self.editor)
        right.addWidget(self.scroll)
        self.editor.test.clicked.connect(self.test_connection)
        self.probe = None
        actions = QHBoxLayout()
        right.addLayout(actions)
        self.remove = button("Удалить", self.delete)
        self.clone = button("Клонировать", self.copy)
        for b in (self.remove, self.clone, button("Сохранить", self.save)):
            actions.addWidget(b)
        actions.addStretch()
        login = button("Войти", self.login)
        login.setDefault(True)
        actions.addWidget(login)
        self.rebuild()

    def test_connection(self):
        session = self.read()
        if session and not self.probe:
            self.probe = create_client(session, self.settings)
            self.setEnabled(False)
            self.editor.test.setText("Проверка…")
            self.start_probe()

    def start_probe(self):
        client = self.probe

        def work():
            try:
                return client.run(lambda channel: channel.normalize("."))
            finally:
                client.close()

        events = Events()
        events.done.connect(self.probe_done)
        QThreadPool.globalInstance().start(Task(work, events))

    def probe_done(self, directory, error):
        if not self.isVisible():
            return
        self.setEnabled(True)
        if isinstance(error, UnknownHost) and confirm_host(self, self.probe, error):
            self.setEnabled(False)
            self.start_probe()
            return
        protocol = self.probe.session.protocol
        self.probe = None
        self.editor.test.setText("Проверить подключение")
        if not error:
            QMessageBox.information(self, protocol, f"Подключение установлено. Домашний каталог — {directory}")
        elif not isinstance(error, UnknownHost):
            QMessageBox.warning(self, "Ошибка подключения", str(error) or type(error).__name__)

    def rebuild(self, focus=None):
        self.search.clear()
        self.tree.clear()
        self.folder.clear()
        self.folder.addItem("Корень", "")
        items = {"": self.tree.invisibleRootItem()}

        def add(parent, title, sid, folder):
            item = QTreeWidgetItem(items[parent], [title])
            item.sid, item.folder = sid, folder
            item.setIcon(0, self.style().standardIcon(
                QStyle.SP_ComputerIcon if sid else QStyle.SP_DirIcon))
            items[sid or folder] = item

        for folder in sorted(self.store.folders):
            parent, _, name = folder.rpartition("/")
            self.folder.addItem(folder, folder)
            add(parent, name, None, folder)
        for s in sorted(self.store.sessions.values(), key=lambda s: s.name.casefold()):
            add(s.folder, s.name, s.id, s.folder)
        self.tree.expandAll()
        if focus in items:
            self.tree.setCurrentItem(items[focus])
        else:
            self.select(None)

    def filter(self, text):
        def visit(item):
            matched = text.casefold() in item.text(0).casefold()
            for i in range(item.childCount()):
                matched |= visit(item.child(i))
            item.setHidden(not matched)
            return matched
        for i in range(self.tree.topLevelItemCount()):
            visit(self.tree.topLevelItem(i))
        self.tree.expandAll()

    def select(self, item, previous=None):
        self.sid = item.sid if item else None
        self.directory = item.folder if item else ""
        self.rename.setEnabled(bool(item and not self.sid))
        self.clone.setEnabled(bool(self.sid))
        self.remove.setEnabled(bool(item))
        s = self.store.sessions.get(self.sid) or self.settings.defaults.session(self.directory)
        if s.remember:
            try:
                secret = keyring.get_password("twinscp", s.id) or ""
                s = replace(s, **{"password" if s.auth == "password" else "passphrase": secret})
            except Exception as exc:
                QMessageBox.warning(self, "Системное хранилище", str(exc))
        self.editor.load(s, None if self.sid else self.settings.defaults)
        if not self.sid:
            self.initial_values = self.editor.values(validate=False)
        self.scroll.verticalScrollBar().setValue(0)

    def apply_settings(self, settings):
        self.settings = settings
        self.editor.show_global_proxy(settings)
        if not self.sid and self.editor.values(validate=False) == self.initial_values:
            self.editor.load(settings.defaults.session(self.folder.currentData()), settings.defaults)
            self.initial_values = self.editor.values(validate=False)

    def new(self):
        folder = self.folder.currentData()
        self.tree.setCurrentItem(None)
        self.select(None)
        self.folder.setCurrentIndex(self.folder.findData(folder))
        self.initial_values = self.editor.values(validate=False)
        self.fields["name"].setFocus()

    def read(self):
        try:
            return Session(**self.editor.values(), id=self.sid or uuid4().hex)
        except ValueError as exc:
            QMessageBox.warning(self, "Сессия", str(exc))

    def forget(self, session):
        if session.remember:
            if keyring.get_password("twinscp", session.id) is not None:
                keyring.delete_password("twinscp", session.id)

    def commit(self, focus=None):
        try:
            self.store.save()
        except OSError as exc:
            QMessageBox.critical(self, "Не удалось сохранить сессии", str(exc))
        self.rebuild(focus)

    def save(self):
        s = self.read()
        if s:
            if any(x.id != s.id and (x.folder, x.name) == (s.folder, s.name)
                   for x in self.store.sessions.values()):
                QMessageBox.warning(self, "Сессия", "Такое имя уже занято в этой папке.")
                return
            try:
                if s.remember:
                    keyring.set_password("twinscp", s.id, s.password or s.passphrase)
                elif s.id in self.store.sessions:
                    self.forget(self.store.sessions[s.id])
            except Exception as exc:
                QMessageBox.warning(self, "Системное хранилище", str(exc))
                return
            s.last_local, s.last_remote = self.store.last_folders(s)
            self.store.sessions[s.id] = s
            self.commit(s.id)

    def login(self):
        self.session = self.read()
        if self.session:
            self.accept()

    def copy(self):
        s = replace(self.store.sessions[self.sid], id=uuid4().hex, remember=False,
                    password="", passphrase="", proxy_password="", last_local="", last_remote="")
        self.store.unique(s)
        self.commit(s.id)

    def folder_action(self, rename):
        parent, _, current = self.directory.rpartition("/")
        name, ok = QInputDialog.getText(self, "Папка", "Название папки",
                                        text=current if rename else "")
        name = name.strip()
        if not ok:
            return
        path = "/".join(filter(None, (parent if rename else self.directory, name)))
        if not name or "/" in name or "\\" in name or path in self.store.folders:
            QMessageBox.warning(self, "Папка", "Недопустимое или занятое имя.")
            return
        if rename:
            self.store.change_folder(self.directory, path)
        self.store.folders.add(path)
        self.commit(path)

    def delete(self):
        target = self.store.sessions[self.sid].name if self.sid else self.directory + " со всем содержимым"
        if QMessageBox.question(self, "Удаление", f"Удалить «{target}»?",
                                QMessageBox.Yes | QMessageBox.No, QMessageBox.No) == QMessageBox.Yes:
            try:
                for s in self.store.sessions.values():
                    if s.id == self.sid or (not self.sid and
                            (s.folder == self.directory or s.folder.startswith(self.directory + "/"))):
                        self.forget(s)
            except Exception as exc:
                QMessageBox.warning(self, "Системное хранилище", str(exc))
                return
            if self.sid:
                del self.store.sessions[self.sid]
            else:
                self.store.change_folder(self.directory)
            self.commit()

    def import_ini(self):
        path = QFileDialog.getOpenFileName(self, "Импорт WinSCP", "", "WinSCP (*.ini);;Все (*)")[0]
        if not path:
            return
        if open_native(self, {"dialog": "import", "path": path}, self.finish_import):
            return
        dlg = QDialog(self)
        dlg.setWindowTitle("Замена префикса пути")
        form = QFormLayout(dlg)
        form.addRow(QLabel("Для каталогов и ключей. Оставьте пустым для сохранения путей."))
        source = QLineEdit(placeholderText="C:\\Projects\\")
        target = QLineEdit(placeholderText="/home/user/projects/")
        form.addRow("Было", source)
        form.addRow("Стало", target)
        buttons = QDialogButtonBox(QDialogButtonBox.Ok | QDialogButtonBox.Cancel)
        buttons.accepted.connect(dlg.accept)
        buttons.rejected.connect(dlg.reject)
        form.addRow(buttons)
        if not dlg.exec():
            return
        try:
            if bool(source.text()) != bool(target.text()):
                raise ValueError("Для замены заполните оба поля.")
            skipped_ftps = []
            sessions = read_ini(path, source.text(), target.text(), skipped_ftps=skipped_ftps)
        except Exception as exc:
            QMessageBox.warning(self, "Ошибка импорта", str(exc))
            return
        self.finish_import(sessions, len(skipped_ftps))

    def finish_import(self, sessions, skipped_ftps):
        for s in sessions:
            self.store.unique(s)
        if sessions:
            self.commit(sessions[0].id)
        message = f"Импортировано сессий: {len(sessions)}"
        if skipped_ftps:
            message += f"\nПропущено сессий с неизвестным режимом FTPS: {skipped_ftps}."
        QMessageBox.information(self, "WinSCP", message)

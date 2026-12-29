"""Services still owned by the Widgets process during the Rust migration."""
import json

import keyring
from PySide6.QtCore import QObject, QProcess, QThreadPool, Slot
from PySide6.QtWidgets import QMessageBox

from core.client import create_client
from core.session_store import Session
from core.sftp_client import UnknownHost
from ui.native_dialogs import native_executable, native_process
from ui.session_manager import confirm_host
from ui.worker import Events, Task


class Credentials:
    """Stage system keyring changes until the Rust file replacement succeeds."""

    def __init__(self, memory):
        self.memory = memory
        self.previous = {}
        self.changes = []

    def read(self, sid, auth, remember):
        values = self.memory.get(sid, {}).copy()
        if remember:
            key = "password" if auth == "password" else "passphrase"
            values[key] = keyring.get_password("twinscp", sid) or ""
        return values

    def prepare(self, changes):
        try:
            self.changes = changes
            for change in changes:
                sid = change["id"]
                if not (change["old"] or change.get("remember")):
                    continue
                old = keyring.get_password("twinscp", sid)
                if change.get("remember"):
                    secrets = change["secrets"]
                    keyring.set_password("twinscp", sid, secrets["password"] or secrets["passphrase"])
                elif old is not None:
                    keyring.delete_password("twinscp", sid)
                else:
                    continue
                self.previous[sid] = old
        except Exception:
            self.rollback()
            raise

    def rollback(self):
        errors = []
        for sid, value in self.previous.items():
            try:
                if value is None:
                    keyring.delete_password("twinscp", sid)
                else:
                    keyring.set_password("twinscp", sid, value)
            except Exception as exc:
                errors.append(str(exc))
        self.previous.clear()
        self.changes.clear()
        if errors:
            raise OSError("Не удалось восстановить системное хранилище. " + "\n".join(errors))

    def commit(self):
        for change in self.changes:
            sid = change["id"]
            self.memory.pop(sid, None)
            if "secrets" in change:
                values = change["secrets"]
                if change["remember"]:
                    values = {"proxy_password": values["proxy_password"]}
                if any(values.values()):
                    self.memory[sid] = values
        self.previous.clear()
        self.changes.clear()


class ManagerHost(QObject):
    def __init__(self, window):
        super().__init__(window)
        self.window = window
        self.credentials = Credentials(window.store.memory)
        self.session = None
        self.probe = None
        self.process = native_process(self)
        self.process.readyReadStandardOutput.connect(self.receive)
        self.process.finished.connect(self.finished)
        self.process.errorOccurred.connect(self.error)

    def start(self):
        self.window.setEnabled(False)
        self.process.start(native_executable(), ["--manager"])

    def reply(self, result=None, error=None):
        data = {"error": str(error) or type(error).__name__} if error else {"result": result}
        self.process.write((json.dumps(data, ensure_ascii=False) + "\n").encode())

    @Slot()
    def receive(self):
        while self.process.canReadLine():
            try:
                message = json.loads(bytes(self.process.readLine()))
                op = message.pop("op")
                if op == "start":
                    self.reply(str(self.window.store.path))
                elif op == "settings":
                    self.reply(self.window.configure(self.window, proxy=message["proxy"]))
                elif op == "credentials":
                    self.reply(self.credentials.read(message["id"], message["auth"], message["remember"]))
                elif op == "prepare":
                    self.reply(self.credentials.prepare(message["changes"]))
                elif op == "commit":
                    self.reply(self.credentials.commit())
                elif op == "rollback":
                    self.reply(self.credentials.rollback())
                elif op == "probe":
                    self.probe = create_client(Session(**message["session"]), self.window.settings)
                    self.start_probe()
                elif op == "login":
                    self.session = Session(**message["session"])
                    self.reply()
                else:
                    raise ValueError("Неизвестный запрос менеджера.")
            except Exception as exc:
                self.reply(error=exc)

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

    @Slot(object, object)
    def probe_done(self, directory, error):
        if isinstance(error, UnknownHost):
            if confirm_host(self.window, self.probe, error):
                self.start_probe()
                return
            self.reply({})
        elif error:
            self.reply(error=error)
        else:
            self.reply({"message": f"Подключение установлено. Домашний каталог — {directory}"})
        self.probe = None

    def error(self, error):
        if error == QProcess.FailedToStart:
            self.finished(-1, QProcess.CrashExit)

    def finished(self, code, status):
        window = self.window
        self.deleteLater()
        window.setEnabled(True)
        window.activateWindow()
        if code or status != QProcess.NormalExit:
            try:
                self.credentials.rollback()
            except OSError as exc:
                QMessageBox.warning(window, "Системное хранилище", str(exc))
            QMessageBox.warning(window, "TwinSCP", "Не удалось открыть менеджер сессий Rust/Qt.")
        elif self.session:
            window.open_session(self.session)
            return
        if not window.tabs.count():
            window.close()

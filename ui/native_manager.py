"""Services still owned by the Widgets process during the Rust migration."""
import json

from PySide6.QtCore import QObject, QProcess, QThreadPool, Slot
from PySide6.QtWidgets import QMessageBox

from core.native_transport import NativeTransport
from core.session_store import Session
from core.sftp_client import UnknownHost
from ui.native_dialogs import native_executable, native_process
from ui.session_manager import confirm_host
from ui.worker import Events, Task


class ManagerHost(QObject):
    def __init__(self, window):
        super().__init__(window)
        self.window = window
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
                elif op == "recall":
                    self.reply(self.window.store.memory.get(message["id"], {}))
                elif op == "cache":
                    memory = self.window.store.memory
                    for sid, value in message["edits"].items():
                        if value is None:
                            memory.pop(sid, None)
                        else:
                            memory[sid] = value
                    self.reply()
                elif op == "probe":
                    self.probe = NativeTransport(Session(**message["session"]), self.window.settings,
                                                 native_executable())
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
                return client.request("probe")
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
            QMessageBox.warning(window, "TwinSCP", "Не удалось открыть менеджер сессий Rust/Qt.")
            self.session = None
        window.manager_finished(self.session)

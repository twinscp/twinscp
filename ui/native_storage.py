"""Run Rust preferences and storage requests over private QProcess pipes."""
import json
from dataclasses import asdict

from PySide6.QtCore import QEventLoop, QProcess, QTimer
from PySide6.QtWidgets import QMessageBox

from core.session_store import CONFIG
from core.settings import ConnectionDefaults, Settings
from ui.native_dialogs import native_executable, native_process


def _call(mode, request, *, timeout=True):
    loop = QEventLoop()
    process = native_process(loop)
    process.finished.connect(loop.quit)
    process.errorOccurred.connect(loop.quit)
    timer = QTimer(loop, singleShot=True)
    timer.timeout.connect(loop.quit)
    process.start(native_executable(), [mode])
    process.write(json.dumps(request, ensure_ascii=False).encode())
    process.closeWriteChannel()
    if timeout:
        timer.start(30000)
    if process.state() != QProcess.NotRunning:
        # Keep paints and worker completions running, serialize user edits.
        loop.exec(QEventLoop.ExcludeUserInputEvents)
    if process.state() != QProcess.NotRunning:
        process.kill()
        process.waitForFinished()
        raise OSError("Истекло время ожидания хранилища TwinSCP.")
    if (process.error() == QProcess.FailedToStart or process.exitCode()
            or process.exitStatus() != QProcess.NormalExit):
        raise OSError("Ошибка запуска хранилища TwinSCP.")
    try:
        reply = json.loads(bytes(process.readAllStandardOutput()))
        if "error" in reply:
            raise OSError(reply["error"])
        return reply["result"]
    except (ValueError, KeyError, TypeError) as exc:
        raise OSError("Недопустимый ответ хранилища TwinSCP.") from exc


def storage(op, path, **params):
    return _call("--storage", dict(op=op, path=str(path), **params))


def _settings(data):
    return Settings(defaults=ConnectionDefaults(**data.pop("defaults")), **data)


def load_preferences(path, parent):
    # Unlocking a system keychain can require interaction.
    result = _call("--storage", dict(op="preferences", path=str(path)), timeout=False)
    if result["warning"]:
        QMessageBox.warning(parent, "Прокси", result["warning"])
    return _settings(result["settings"])


def edit_preferences(path, settings, proxy):
    request = dict(path=str(path), settings=asdict(settings), proxy=proxy)
    data = _call("--preferences", request, timeout=False)
    return _settings(data) if data is not None else None


def read_settings(path):
    return _settings(storage("load", path))


def write_settings(path, settings):
    public = asdict(settings)
    del public["proxy_password"]
    storage("save", path, settings=public)


class NativeStore:
    """The Rust manager owns the tree. Tabs only submit history patches."""

    def __init__(self, path=CONFIG / "sessions.json"):
        self.path = path
        self.pending = []
        self.memory = {}
        storage("check", path)

    @staticmethod
    def last_folders(session):
        return session.last_local, session.last_remote

    def remember_folders(self, session, local, remote):
        if not session.remember_folders or not (local or remote):
            return False
        fields = ("id", "host", "user", "protocol", "port", "tls_mode", "local", "remote")
        update = {field: getattr(session, field) for field in fields}
        self.pending.append(dict(update, last_local=local or "", last_remote=remote or ""))
        return True

    def save(self):
        storage("history", self.path, updates=self.pending)
        self.pending.clear()

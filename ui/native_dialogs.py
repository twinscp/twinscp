"""Transitional boundary between the Widgets client and the Rust Qt Quick dialogs."""
import json
import os
import sys

import PySide6
from PySide6.QtCore import QProcess, QProcessEnvironment
from PySide6.QtWidgets import QApplication, QMessageBox

from core.session_store import Session


def decode_reply(payload, dialog):
    reply = json.loads(payload)
    if reply is None:
        return None  # The user closed the window or pressed Escape.
    if not isinstance(reply, dict):
        raise ValueError("Недопустимый ответ диалога.")
    if "error" in reply:
        raise ValueError(reply["error"])
    if dialog == "permissions":
        mode = reply.get("mode")
        if type(mode) is not int or not 0 <= mode <= 0o7777:
            raise ValueError("Недопустимый режим доступа.")
        return (mode,)

    # Always assign fresh IDs and default authentication settings in Session.
    # Do not let an import choose a keyring account or supply a password.
    fields = {"name", "folder", "host", "user", "protocol", "tls_mode", "port", "local", "remote", "key"}
    rows, skipped = reply["sessions"], reply["skipped_ftps"]
    if not isinstance(rows, list) or type(skipped) is not int or skipped < 0:
        raise ValueError("Недопустимый результат импорта.")
    for row in rows:
        if (not isinstance(row, dict) or set(row) != fields
                or type(row["port"]) is not int or not 1 <= row["port"] <= 65535
                or any(not isinstance(row[k], str) for k in fields - {"port"})):
            raise ValueError("Недопустимые поля сессии.")
    return [Session(**row) for row in rows], skipped


def native_executable():
    return QApplication.instance().property("nativeDialogs")


def native_process(owner):
    process = QProcess(owner)
    if sys.platform == "win32":
        # PySide6 prepends its own Qt DLLs to PATH. The MinGW child must
        # instead load the Qt SDK that its CXX-Qt bridge was linked against.
        env = QProcessEnvironment.systemEnvironment()
        pyside = os.path.normcase(os.path.dirname(PySide6.__file__))
        paths = env.value("PATH").split(os.pathsep)
        env.insert("PATH", os.pathsep.join(p for p in paths if os.path.normcase(p) != pyside))
        process.setProcessEnvironment(env)
    return process


def open_native(owner, request, accepted):
    """Return False to use the original dialog when running main.py directly."""
    executable = native_executable()
    if not executable:
        return False
    window = owner.window()
    process = native_process(owner)
    window.setEnabled(False)

    def done(code, status):
        window.setEnabled(True)
        window.activateWindow()
        process.deleteLater()
        try:
            if status != QProcess.NormalExit or code != 0:
                raise ValueError("Не удалось запустить диалог Rust/Qt. Проверьте установку Qt.")
            result = decode_reply(bytes(process.readAllStandardOutput()), request["dialog"])
        except (KeyError, TypeError, ValueError) as exc:
            QMessageBox.warning(window, "TwinSCP", str(exc))
            return
        if result is not None:
            accepted(*result)

    def handle_error(error):
        # FailedToStart is the only startup error without a finished signal.
        if error == QProcess.FailedToStart:
            done(-1, QProcess.CrashExit)

    process.errorOccurred.connect(handle_error)
    process.finished.connect(done)
    process.start(executable, ["--dialog"])
    process.write(json.dumps(request, ensure_ascii=False).encode("utf-8"))
    process.closeWriteChannel()
    return True

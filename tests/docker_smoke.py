"""Run manually with python -m tests.docker_smoke after docker compose up."""
import base64
import subprocess
from contextlib import closing
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from uuid import uuid4

import paramiko
from unittest.mock import patch

from core.ftp_client import FTPChannel
from core.session_store import Session
from core.client import create_client, permissions

LOGIN = dict(host="127.0.0.1", user="tester", password="twinscp")
DATA = bytes(range(256)) * 1024


def roundtrip(channel):
    folder = channel.normalize(".").rstrip("/") + "/test-" + uuid4().hex
    channel.mkdir(folder)
    path = folder + "/пример файла.bin"
    try:
        channel.putfo(BytesIO(DATA), path, len(DATA))
        channel.rename(path, folder + "/new.bin")
        path = folder + "/new.bin"
        assert "new.bin" in channel.listdir(folder)
        result = BytesIO()
        channel.getfo(path, result)
        assert result.getvalue() == DATA
    finally:
        if path.split("/")[-1] in channel.listdir(folder):
            channel.remove(path)
        channel.rmdir(folder)


def main():
    for protocol, port, mode in [
        ("FTP", 2121, "explicit"),
        ("FTPS", 2121, "explicit"),
        ("FTPS", 2990, "implicit"),
    ]:
        session = Session(**LOGIN, protocol=protocol, port=port, tls_mode=mode,
                          ca_file="twinscp-test.pem")
        with closing(FTPChannel(session)) as channel:
            roundtrip(channel)
        print(protocol, port, "OK")

    public = subprocess.check_output(
        ["docker", "compose", "exec", "-T", "ssh", "cat", "/keys/host.pub"]
    ).split()[1]
    key = paramiko.Ed25519Key(data=base64.b64decode(public))
    for protocol in ("SFTP", "SCP"):
        session = Session(**LOGIN, protocol=protocol, port=2222, auth="password", use_config=False)
        with closing(create_client(session)) as client:
            client.ssh.get_host_keys().add("[127.0.0.1]:2222", key.get_name(), key)
            if protocol == "SCP":
                with patch.object(paramiko.SSHClient, "open_sftp", side_effect=AssertionError):
                    client.run(roundtrip)
                    scp_ui(session, key)
            else:
                client.run(roundtrip)
        print(protocol, "OK")


def scp_ui(session, key):
    import os
    import time
    from contextlib import ExitStack
    os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
    from PySide6.QtCore import Qt
    from PySide6.QtWidgets import QApplication, QMessageBox, QInputDialog
    from core.session_store import Store
    from ui.main_window import MainWindow
    from ui.session_manager import SessionManager

    app = QApplication.instance() or QApplication([])
    with TemporaryDirectory() as tmp, ExitStack() as stack:
        root = Path(tmp)
        hosts = root / "known_hosts"
        hosts.write_text(f"[127.0.0.1]:2222 ssh-ed25519 {key.get_base64()}\n", encoding="ascii")
        stack.enter_context(patch("core.sftp_client.HOSTS", hosts))
        warning = stack.enter_context(patch.object(QMessageBox, "warning"))
        info = stack.enter_context(patch.object(QMessageBox, "information"))

        def wait(done):
            deadline = time.monotonic() + 30
            while not done():
                app.processEvents()
                time.sleep(.005)
                assert time.monotonic() < deadline, "Qt timeout"
            assert not warning.called, warning.call_args

        name = "тест ' $x " + uuid4().hex
        renamed = uuid4().hex
        session.local = str(root)
        session.strict = True
        folder = root / name
        folder.mkdir()
        (folder / "test.bin").write_bytes(DATA * 4)
        (folder / "empty").touch()
        (folder / "edit.txt").write_bytes(b"first")
        store = Store(root / "sessions.json")
        dialog = SessionManager(store)
        dialog.show()
        dialog.editor.load(session)
        assert dialog.editor.protocol.currentText() == "SCP"
        dialog.editor.test.click()
        wait(lambda: dialog.probe is None)
        assert info.call_args.args[1] == "SCP"
        dialog.save()
        assert Store(store.path).sessions[dialog.sid].protocol == "SCP"
        session = dialog.read()
        dialog.close()
        window = MainWindow(store)
        window.show()
        page = window.open_session(session)
        wait(lambda: not page.busy)

        def operate(pane, key, filename):
            pane.tree.setCurrentItem(pane.tree.findItems(filename, Qt.MatchExactly)[0])
            page.operate(key, pane)
            wait(lambda: not page.busy)

        try:
            operate(page.left, 5, name)
            with patch.object(QInputDialog, "getText", return_value=(renamed, True)):
                operate(page.right, 6, name)
            remote = page.right.folder + "/" + renamed
            path = remote + "/edit.txt"
            page.client.run(lambda ch: permissions(ch, path, 0o640))
            try:
                page.client.run(lambda ch: ch.upload_new(BytesIO(b"x"), path, 1, None))
            except FileExistsError:
                pass
            else:
                raise AssertionError("SCP overwrote existing file")
            page.load(page.right, remote)
            page.load(page.left, str(folder))
            wait(lambda: not page.busy)
            window.close_tab(0)
            wait(lambda: not window.retiring)
            window.store = Store(store.path)
            page = window.open_session(session)
            wait(lambda: not page.busy)
            assert (page.left.folder, page.right.folder) == (str(folder), remote)
            page.load(page.left, str(root))
            wait(lambda: not page.busy)
            with patch("core.file_watcher.launch_editor") as launch:
                operate(page.right, 4, "edit.txt")
                wait(lambda: launch.called)
                local = launch.call_args.args[0]
                assert local.read_bytes() == b"first"
                local.write_bytes(b"updated")
                wait(lambda: window.notice.isActive())
            assert page.client.run(lambda ch: permissions(ch, path)) == 0o640
            page.client.ssh.get_transport().close()
            page.load(page.right, session.remote or ".")
            wait(lambda: not page.busy)
            operate(page.right, 5, renamed)
            assert (root / renamed / "test.bin").read_bytes() == DATA * 4
            assert (root / renamed / "edit.txt").read_bytes() == b"updated"
            assert (root / renamed / "empty").read_bytes() == b""
            with patch.object(QMessageBox, "question", return_value=QMessageBox.Yes):
                operate(page.right, 8, renamed)
            assert renamed not in page.client.run(lambda ch: ch.listdir("."))
        finally:
            window.close_tab(0)
            wait(lambda: not window.retiring)
            window.close()


if __name__ == "__main__":
    main()


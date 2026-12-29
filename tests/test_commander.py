import os
import socket
import tempfile
import threading
import time
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from pathlib import Path
from unittest.mock import patch

import paramiko as ssh

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtCore import Qt, QTimer
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QInputDialog, QMessageBox, QPushButton

from core.session_store import Store, Session
from core.settings import Settings, expire_copies
from ui.viewer_dialog import ViewerDialog
from ui.main_window import MainWindow
from ui.session_manager import SessionManager
from tests.stage_four import StageFour


class Login(ssh.ServerInterface):
    def __init__(self, limit):
        self.opened = []
        self.limit = limit

    def check_auth_password(self, username, password):
        return ssh.AUTH_SUCCESSFUL if password == "test" else ssh.AUTH_FAILED

    def check_channel_request(self, kind, chanid):
        if len(self.opened) >= self.limit:
            return ssh.OPEN_FAILED_RESOURCE_SHORTAGE
        self.opened.append(chanid)
        return ssh.OPEN_SUCCEEDED if kind == "session" else ssh.OPEN_FAILED_ADMINISTRATIVELY_PROHIBITED


class Sandbox(ssh.SFTPServerInterface):
    def __init__(self, server, root, changes):
        super().__init__(server)
        self.root = root
        self.changes = changes

    def local(self, path):
        p = (self.root / path.lstrip("/")).resolve()
        if not p.is_relative_to(self.root):
            raise PermissionError(path)
        return p

    def list_folder(self, path):
        if not self.local(path).is_dir():
            return ssh.SFTP_NO_SUCH_FILE
        items = []
        for p in self.local(path).iterdir():
            a = ssh.SFTPAttributes.from_stat(p.stat())
            a.filename = p.name
            items.append(a)
        return items

    def lstat(self, path):
        try:
            return ssh.SFTPAttributes.from_stat(self.local(path).lstat())
        except FileNotFoundError:
            return ssh.SFTP_NO_SUCH_FILE

    stat = lstat

    def chattr(self, path, attr):
        target = self.local(path)
        target.chmod(attr.st_mode)
        self.changes.append((target, attr.st_mode))
        return ssh.SFTP_OK

    def open(self, path, flags, attr):
        handle = ssh.SFTPHandle(flags)
        if flags & os.O_WRONLY:
            handle.writefile = self.local(path).open("xb" if flags & os.O_EXCL else "wb")
        else:
            handle.readfile = self.local(path).open("rb")
        return handle

    def mkdir(self, path, attr):
        self.local(path).mkdir()
        return ssh.SFTP_OK

    def rename(self, old, new):
        self.local(old).rename(self.local(new))
        return ssh.SFTP_OK

    def remove(self, path):
        self.local(path).unlink()
        return ssh.SFTP_OK

    def rmdir(self, path):
        self.local(path).rmdir()
        return ssh.SFTP_OK


class Commander(StageFour, unittest.TestCase):
    def setUp(self):
        self.app = QApplication.instance() or QApplication([])
        stack = ExitStack()
        self.addCleanup(stack.close)
        root = Path(stack.enter_context(tempfile.TemporaryDirectory())).resolve()
        self.local = root / "local"
        self.remote = root / "remote"
        for p in (self.local, self.remote):
            (p / "two").mkdir(parents=True)
        self.warning = stack.enter_context(patch.object(QMessageBox, "warning"))
        self.info = stack.enter_context(patch.object(QMessageBox, "information"))
        stack.enter_context(patch.object(QMessageBox, "question", return_value=QMessageBox.Yes))
        listener = stack.enter_context(socket.socket())
        listener.bind(("127.0.0.1", 0))
        listener.listen()
        self.port = listener.getsockname()[1]
        key = ssh.RSAKey.generate(2048)
        self.transports = []
        self.changes = []
        self.server_limit = 100

        def serve():
            while True:
                try:
                    sock, _ = listener.accept()
                except OSError:
                    return
                t = ssh.Transport(sock)
                self.transports.append(t)
                t.add_server_key(key)
                t.set_subsystem_handler("sftp", ssh.SFTPServer, Sandbox, self.remote, self.changes)
                t.start_server(event=threading.Event(), server=Login(self.server_limit))

        threading.Thread(target=serve, daemon=True).start()
        self.window = MainWindow(Store(root / "sessions.json"))
        self.window.show()
        self.addCleanup(self.shutdown)

    def shutdown(self):
        self.window.close()
        self.wait(lambda: not self.window.retiring)
        for t in self.transports:
            t.close()
        self.info.assert_not_called()

    def wait(self, ready):
        deadline = time.monotonic() + 10
        while not ready():
            self.app.processEvents()
            time.sleep(.005)
            self.assertLess(time.monotonic(), deadline)
        self.app.processEvents()
        if self.warning.called:
            self.fail(str(self.warning.call_args))

    def open_page(self, limit=5, *, proxy="direct"):
        page = self.window.open_session(Session(
            name="Pool", host="127.0.0.1", port=self.port, user="dev",
            password="test", local=str(self.local), remote="/",
            use_config=False, max_channels=limit, proxy=proxy))
        self.wait(lambda: not page.busy)
        return page

    def edit_remote(self, page, name, double=False):
        tree = self.select_file(page, name)
        item = tree.currentItem()
        with patch("core.file_watcher.launch_editor") as launch:
            if double:
                pos = tree.visualItemRect(item).center()
                QTest.mouseClick(tree.viewport(), Qt.LeftButton, pos=pos)
                QTest.mouseDClick(tree.viewport(), Qt.LeftButton, pos=pos)
            else:
                QTest.keyClick(tree, Qt.Key_F4)
            self.wait(lambda: launch.called)
            return launch.call_args.args[0]

    def test_edit_lifecycle(self):
        target = self.remote / "файл 1.txt"
        target.write_bytes(b"first")
        other = self.remote / "two" / target.name
        other.write_bytes(b"second")
        page = self.open_page()
        local = self.edit_remote(page, target.name)
        self.assertEqual(local.read_bytes(), b"first")
        page.load(page.right, "/two")
        self.wait(lambda: not page.busy)
        second = self.edit_remote(page, target.name, double=True)
        self.assertNotEqual(local.parent, second.parent)
        self.assertEqual(second.read_bytes(), b"second")
        page.client.ssh.get_transport().close()
        temp = local.with_suffix(".tmp")
        temp.write_bytes(b"atomic")
        temp.replace(local)
        self.wait(lambda: target.read_bytes() == b"atomic" and self.window.notice.isActive())
        self.assertIn("Загружено: /" + target.name, self.window.statusBar().currentMessage())
        self.assertEqual(other.read_bytes(), b"second")
        second.write_bytes(b"saved before close")
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)
        self.assertEqual(other.read_bytes(), b"saved before close")
        self.assertFalse(local.parent.parent.exists())

    def test_edit_in_two_tabs(self):
        target = self.remote / "same.txt"
        target.write_bytes(b"first")
        page = self.open_page()
        local = self.edit_remote(page, target.name)
        other = self.open_page()
        second = self.edit_remote(other, target.name)
        self.assertNotEqual(local.parent.parent, second.parent.parent)
        local.write_bytes(b"background")
        self.wait(lambda: target.read_bytes() == b"background" and self.window.notice.isActive())
        self.assertEqual(second.read_bytes(), b"first")
        self.assertEqual(page.right.tree.currentItem().text(1), "10 B")
        self.assertTrue(self.window.statusBar().styleSheet())
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)
        self.assertFalse(local.exists())
        self.assertTrue(second.is_file())
        self.wait(lambda: not self.window.notice.isActive())
        self.assertFalse(self.window.statusBar().styleSheet())

    def test_local_edit(self):
        target = self.local / "local.txt"
        target.write_bytes(b"local")
        page = self.open_page()
        tree = page.left.tree
        tree.setCurrentItem(tree.findItems(target.name, Qt.MatchExactly)[0])
        with patch("core.file_watcher.launch_editor") as launch:
            page.operate(4, page.left)
            self.wait(lambda: launch.called)
            launch.assert_called_once_with(target, "")
        self.assertFalse(page.editor.documents)

    def test_local_view_and_retention(self):
        target = self.local / "note"
        target.write_text("local file")
        (self.remote / "copy").write_bytes(b"remote")
        page = self.open_page()
        tree = self.select_file(page, target.name, remote=False)
        QTest.keyClick(tree, Qt.Key_F3)
        dialog = self.viewer(page)
        self.assertEqual(dialog.text.toPlainText(), "local file")
        dialog.close()
        self.assertIsNone(page.editor)
        page.apply_settings(Settings(retention_days=3))
        with patch("core.settings.temp_root", return_value=self.local), \
                patch("core.file_watcher.temp_root", return_value=self.local):
            local = self.edit_remote(page, "copy")
            expire_copies(0)
            self.assertTrue(local.exists())
            self.window.close_tab(0)
            self.wait(lambda: not self.window.retiring)
            expire_copies(3)
            self.assertTrue(local.exists())
            expire_copies(0)
            self.assertFalse(local.exists())

    def test_swap_panels_while_connected(self):
        (self.remote / "copy.bin").write_bytes(b"test")
        (self.remote / ".hidden").touch()
        page = self.open_page()
        selected = self.select_file(page, "copy.bin")
        page.apply_settings(Settings(swap_panels=True, show_hidden=True))
        self.assertIs(page.splitter.widget(0), page.right)
        self.assertEqual(selected.currentItem().text(0), "copy.bin")
        self.assertTrue(selected.findItems(".hidden", Qt.MatchExactly))
        page.operate(5, page.right)
        self.wait(lambda: not page.busy)
        self.assertEqual((self.local / "copy.bin").read_bytes(), b"test")
        page.apply_settings(Settings())
        self.assertIs(page.splitter.widget(0), page.left)

    def test_unsent_copy_survives_cleanup(self):
        target = self.remote / "manual"
        target.write_bytes(b"remote")
        page = self.open_page()
        page.apply_settings(Settings(auto_upload=False))
        with patch("core.settings.temp_root", return_value=self.local), \
                patch("core.file_watcher.temp_root", return_value=self.local), \
                patch("core.file_watcher.signature", return_value=(1, 6, 0, 0)), \
                patch("core.file_watcher.Observer", side_effect=OSError("no observer")), \
                patch.object(QMessageBox, "information") as info:
            local = self.edit_remote(page, target.name)
            local.write_bytes(b"unsent")
            self.window.close_tab(0)
            self.wait(lambda: not self.window.retiring)
            self.assertIn(str(local), info.call_args.args[2])
            expire_copies(0)
            self.assertEqual(target.read_bytes(), b"remote")
            self.assertEqual(local.read_bytes(), b"unsent")

    def test_same_size_save_with_unchanged_timestamps(self):
        target = self.remote / "same-size.txt"
        target.write_bytes(b"first")
        page = self.open_page()
        with patch("core.file_watcher.signature", return_value=(1, 5, 0, 0)):
            local = self.edit_remote(page, target.name)
            local.write_bytes(b"other")
            self.wait(lambda: target.read_bytes() == b"other")
            self.window.close_tab(0)
            self.wait(lambda: not self.window.retiring)
            self.assertFalse(local.exists())

    def test_retention_with_mixed_edits(self):
        (self.remote / "synced").write_bytes(b"untouched")
        (self.remote / "manual").write_bytes(b"remote")
        page = self.open_page()
        page.apply_settings(Settings(auto_upload=False, retention_days=2))
        with patch("core.settings.temp_root", return_value=self.local), \
                patch("core.file_watcher.temp_root", return_value=self.local), \
                patch.object(QMessageBox, "information") as info:
            copy = self.edit_remote(page, "synced")
            unsent = self.edit_remote(page, "manual")
            unsent.write_bytes(b"pending")
            self.wait(lambda: self.window.send.isVisible())
            page.apply_settings(Settings(auto_upload=True, retention_days=2))
            self.window.close_tab(0)
            self.wait(lambda: not self.window.retiring)
            self.assertIn(str(unsent), info.call_args.args[2])
            self.assertNotIn(str(copy), info.call_args.args[2])
            expire_copies(2)
            self.assertTrue(copy.exists())
            expire_copies(0)
            self.assertFalse(copy.exists())
            self.assertEqual(unsent.read_bytes(), b"pending")
            self.assertEqual((self.remote / "manual").read_bytes(), b"remote")

    def test_edit_while_uploading(self):
        target = self.remote / "slow.txt"
        target.write_bytes(b"initial")
        page = self.open_page()
        local = self.edit_remote(page, target.name)
        started = threading.Event()
        release = threading.Event()
        original = Sandbox.open

        def delayed(server, path, flags, attr):
            if flags & os.O_WRONLY:
                started.set()
                release.wait(5)
            return original(server, path, flags, attr)

        with patch.object(Sandbox, "open", delayed):
            local.write_bytes(b"first")
            try:
                self.assertTrue(started.wait(3))
                for i in range(50):
                    temp = local.with_suffix(".tmp")
                    temp.write_bytes(str(i).encode())
                    temp.replace(local)
                page.load(page.right, "/two")
                self.wait(lambda: page.right.folder == "/two")
            finally:
                release.set()
            self.wait(lambda: target.read_bytes() == b"49")

    def test_editor_polling_and_error(self):
        target = self.remote / "fallback.txt"
        target.write_bytes(b"old")
        page = self.open_page()
        errors = []
        page.edit_error.disconnect(self.window.show_edit_error)
        page.edit_error.connect(errors.append)
        with patch("core.file_watcher.Observer", side_effect=OSError("no observer")):
            local = self.edit_remote(page, target.name)
        with patch.object(Sandbox, "open", return_value=ssh.SFTP_PERMISSION_DENIED):
            local.write_bytes(b"retry")
            self.wait(lambda: bool(errors))
        self.assertEqual(target.read_bytes(), b"old")
        self.assertIn(str(local), errors[0])
        self.assertEqual(local, self.edit_remote(page, target.name))
        self.assertEqual(local.read_bytes(), b"retry")
        temp = local.with_suffix(".tmp")
        temp.write_bytes(b"")
        temp.replace(local)
        self.wait(lambda: target.read_bytes() == b"" and self.window.notice.isActive())

    def test_failed_edit_preserved_after_close(self):
        target = self.remote / "protected.txt"
        target.write_bytes(b"old")
        page = self.open_page()
        errors = []
        page.edit_error.disconnect(self.window.show_edit_error)
        page.edit_error.connect(errors.append)
        with patch("core.file_watcher.tempfile.gettempdir", return_value=str(self.local)):
            local = self.edit_remote(page, target.name)
        with patch.object(Sandbox, "open", return_value=ssh.SFTP_PERMISSION_DENIED):
            local.write_bytes(b"recover this")
            self.window.close_tab(0)
            self.wait(lambda: not self.window.retiring)
        self.assertEqual(len(errors), 1)
        self.assertIn(str(local), errors[0])
        self.assertEqual(local.read_bytes(), b"recover this")
        self.assertEqual(target.read_bytes(), b"old")

    def test_transfer_and_navigation_share_transport(self):
        folder = self.local / "batch"
        folder.mkdir()
        for i in range(7):
            (folder / str(i)).write_bytes(os.urandom(16384))
        page = self.open_page()
        transport = page.client.ssh.get_transport()
        started = threading.Semaphore(0)
        release = threading.Event()
        original = Sandbox.open

        def delayed(server, path, flags, attr):
            started.release()
            release.wait(8)
            return original(server, path, flags, attr)

        def editor(channel):
            self.assertEqual(channel.normalize("."), "/")
            started.release()
            release.wait(8)

        with patch.object(Sandbox, "open", delayed), ThreadPoolExecutor(1) as pool:
            try:
                page.left.tree.setCurrentItem(page.left.tree.findItems("batch", Qt.MatchExactly)[0])
                page.operate(5, page.left)
                for _ in range(3):
                    self.assertTrue(started.acquire(timeout=3))
                self.assertFalse(started.acquire(timeout=0.1))
                future = pool.submit(page.client.run, editor)
                self.assertTrue(started.acquire(timeout=3))
                page.load(page.right, "/two")
                self.wait(lambda: page.right.folder == "/two")
                self.assertTrue(page.transferring)
                self.assertIs(page.client.ssh.get_transport(), transport)
                self.assertEqual(len(self.transports[-1].server_object.opened), 5)
            finally:
                release.set()
            future.result(timeout=3)
            self.wait(lambda: not page.busy)
        self.assertEqual(page.right.folder, "/two")
        self.assertEqual(len(self.transports[-1].server_object.opened), 5)
        for file in folder.iterdir():
            self.assertEqual(file.read_bytes(), (self.remote / "batch" / file.name).read_bytes())
        page.load(page.right, "/")
        self.wait(lambda: not page.busy)
        page.right.tree.setCurrentItem(page.right.tree.findItems("batch", Qt.MatchExactly)[0])
        page.load(page.left, str(self.local / "two"))
        self.wait(lambda: not page.busy)
        page.operate(5, page.right)
        self.wait(lambda: not page.busy)
        for file in folder.iterdir():
            self.assertEqual(file.read_bytes(), (self.local / "two/batch" / file.name).read_bytes())
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)
        self.assertFalse(transport.is_active())

    def test_close_tab_during_copy(self):
        data = os.urandom(16384)
        (self.local / "file.bin").write_bytes(data)
        page = self.open_page()
        ready = threading.Event()
        release = threading.Event()
        original = Sandbox.open

        def delayed(server, path, flags, attr):
            ready.set()
            release.wait(5)
            return original(server, path, flags, attr)

        with patch.object(Sandbox, "open", delayed):
            page.left.tree.setCurrentItem(page.left.tree.findItems("file.bin", Qt.MatchExactly)[0])
            page.operate(5, page.left)
            try:
                self.assertTrue(ready.wait(3))
                self.window.close_tab(0)
                self.assertIn(page, self.window.retiring)
            finally:
                release.set()
            self.wait(lambda: not self.window.retiring)
        self.assertEqual((self.remote / "file.bin").read_bytes(), data)
        self.assertIsNone(page.client.ssh.get_transport())

    def test_last_tab_of_project_owns_folders(self):
        first = self.open_page()
        session = first.client.session
        store = self.window.store
        store.unique(session)
        store.save()
        second = self.window.open_session(session)
        first.load(first.left, str(self.local / "two"))
        second.load(second.right, "/two")
        self.wait(lambda: not first.busy and not second.busy)
        self.window.close_tab(0)
        self.assertEqual(Store(store.path).last_folders(session), ("", ""))
        self.window.close_tab(0)
        # Reopening before network teardown finishes must use the final tab.
        reopened = self.window.open_session(session)
        self.wait(lambda: not reopened.busy and not self.window.retiring)
        self.assertEqual((reopened.left.folder, reopened.right.folder), (str(self.local), "/two"))
        other = self.open_page()
        self.assertEqual(other.right.folder, "/")

    def test_exit_prefers_active_tab(self):
        first = self.open_page()
        session = first.client.session
        store = self.window.store
        store.unique(session)
        store.save()
        second = self.window.open_session(session)
        first.apply_settings(Settings(swap_panels=True))
        first.load(first.left, str(self.local / "two"))
        first.load(first.right, "/two")
        self.wait(lambda: not first.busy and not second.busy)
        self.window.tabs.setCurrentWidget(first)
        self.window.close()
        self.wait(lambda: not self.window.retiring)
        self.assertEqual(Store(store.path).last_folders(session), (str(self.local / "two"), "/two"))

    def test_single_channel_and_server_limit(self):
        for limit in (1, 5):
            with self.subTest(limit=limit):
                self.server_limit = 1
                page = self.open_page(limit)
                release = threading.Event()
                ready = threading.Event()

                def hold(channel):
                    ready.set()
                    release.wait(5)
                    return channel

                with ThreadPoolExecutor(2) as pool:
                    first = pool.submit(page.client.run, hold, transfer=True)
                    try:
                        self.assertTrue(ready.wait(2))
                        second = pool.submit(page.client.run, lambda channel: channel)
                        time.sleep(0.1)
                        self.assertFalse(second.done())
                    finally:
                        release.set()
                    self.assertIs(first.result(timeout=2), second.result(timeout=2))
                self.assertEqual(len(self.transports[-1].server_object.opened), 1)
                self.window.close_tab(0)
                self.wait(lambda: not self.window.retiring)

    def test_command_bar_and_exit(self):
        buttons = {b.text().split()[0]: b for b in self.window.findChildren(QPushButton)
                   if b.text().startswith(("F", "Alt+"))}
        self.assertEqual(list(buttons), ["F3", "F4", "F5", "F6", "F7", "F8", "F9", "Alt+F4"])
        self.window.activateWindow()
        self.app.processEvents()
        QTest.keyClick(self.window, Qt.Key_F4, Qt.AltModifier)
        self.assertFalse(self.window.isVisible())

    def test_global_proxy_shortcut_in_session_editor(self):
        seen = {}

        def edit_settings():
            dialog = self.app.activeModalWidget()
            seen["section"] = dialog.nav.currentItem().text()
            dialog.proxy.setCurrentIndex(dialog.proxy.findData("HTTP"))
            dialog.proxy_host.setText("proxy.example.org")
            dialog.accept()

        def edit_session():
            manager = self.app.activeModalWidget()
            manager.fields["host"].setText("draft.example.org")
            manager.editor.use_global_proxy.click()
            QTimer.singleShot(0, edit_settings)
            manager.editor.global_proxy_settings.click()
            seen["draft"] = manager.fields["host"].text()
            seen["proxy"] = manager.settings.resolve_proxy(manager.read()).proxy_host
            seen["status"] = manager.editor.global_proxy_status.text()
            manager.reject()

        QTimer.singleShot(0, edit_session)
        self.window.manager()
        self.assertIn("proxy.example.org:8080", seen.pop("status"))
        self.assertEqual(seen, {"section": "Прокси", "draft": "draft.example.org", "proxy": "proxy.example.org"})
        self.assertEqual(Settings.load(self.window.settings_path).proxy_host, "proxy.example.org")
        self.assertFalse(self.window.store.sessions)

    def test_close_manager_without_tabs(self):
        QTimer.singleShot(0, lambda: self.app.activeModalWidget().close())
        self.window.manager()
        self.assertFalse(self.window.isVisible())

    def test_close_manager_with_session(self):
        page = self.window.open_session(Session(
            name="Test", host="127.0.0.1", port=self.port, user="dev",
            password="test", local=str(self.local), remote="/", use_config=False))
        self.wait(lambda: not page.busy)
        QTimer.singleShot(0, lambda: QTest.keyClick(self.app.activeModalWidget(), Qt.Key_Escape))
        self.window.manager()
        self.assertTrue(self.window.isVisible())
        self.assertIs(self.window.tabs.currentWidget(), page)
        self.assertTrue(page.client.ssh.get_transport().is_active())

    def test_probe(self):
        manager = SessionManager(self.window.store, self.window)
        manager.show()
        manager.fields["host"].setText("127.0.0.1")
        manager.fields["user"].setText("dev")
        manager.fields["password"].setText("test")
        manager.port.setValue(self.port)
        manager.editor.config.setChecked(False)
        with patch.object(QMessageBox, "information") as info:
            manager.editor.test.click()
            self.wait(lambda: manager.probe is None)
            info.assert_called_once()
        self.assertFalse(self.window.store.sessions)
        self.assertEqual(self.window.tabs.count(), 0)
        manager.close()

    def test_paired_transfer(self):
        def start(name, local, remote):
            page = self.window.open_session(Session(name=name, host="127.0.0.1", user="dev",
                                                    password="test", port=self.port,
                                                    local=str(local), remote=remote))
            self.wait(lambda: not page.busy)
            return page

        def select(pane, name):
            pane.tree.setFocus()
            pane.tree.setCurrentItem(pane.tree.findItems(name, Qt.MatchExactly)[0])

        def press(key):
            QTest.keyClick(page.active.tree, key)
            self.wait(lambda: not page.busy)

        folder = self.local / "site"
        folder.mkdir()
        data = os.urandom(180000)
        (folder / "test.bin").write_bytes(data)
        page = start("One", self.local, "/")
        second = start("Two", self.local / "two", "/two")
        QTest.keyClick(second.left.tree, Qt.Key_Tab, Qt.ControlModifier)
        self.assertIs(self.window.tabs.currentWidget(), page)
        self.assertEqual((page.left.folder, page.right.folder), (str(self.local), "/"))
        self.assertEqual((second.left.folder, second.right.folder), (str(self.local / "two"), "/two"))
        transport = page.client.ssh.get_transport()
        transport.close()
        page.right.refresh()
        self.wait(lambda: not page.busy)
        self.assertIsNot(transport, page.client.ssh.get_transport())
        select(page.left, "site")
        press(Qt.Key_F5)
        self.assertEqual((self.remote / "site/test.bin").read_bytes(), data)
        press(Qt.Key_Tab)
        self.assertIs(page.active, page.right)
        select(page.right, "site")
        press(Qt.Key_Return)
        self.assertEqual(page.right.folder, "/site")
        press(Qt.Key_Backspace)
        with patch.object(QInputDialog, "getText", return_value=("new", True)):
            press(Qt.Key_F7)
        self.assertTrue((self.remote / "new").is_dir())
        select(page.right, "site")
        with patch.object(QInputDialog, "getText", return_value=("copy", True)):
            press(Qt.Key_F6)
        select(page.right, "copy")
        press(Qt.Key_F5)
        self.assertEqual((self.local / "copy/test.bin").read_bytes(), data)
        select(page.right, "copy")
        press(Qt.Key_F8)
        self.assertFalse((self.remote / "copy").exists())
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)
        self.assertIsNone(page.client.ssh.get_transport())
        self.assertIs(self.window.tabs.currentWidget(), second)


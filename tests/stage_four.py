"""Exercise the same UI paths against each local protocol server."""
import os
import stat
from io import BytesIO
from unittest.mock import patch

from PySide6.QtCore import Qt, QTimer
from PySide6.QtGui import QImage
from PySide6.QtTest import QTest

from core.settings import Settings
from core.session_store import Store
from tests.proxy_server import local_proxy
from ui.chmod_dialog import ChmodDialog
from ui.session_manager import SessionManager
from ui.settings_dialog import SettingsDialog
from ui.viewer_dialog import ViewerDialog


class StageFour:
    def test_restore_last_folders(self):
        local = self.local / "Мой проект"
        remote = self.remote / "каталог"
        local.mkdir()
        remote.mkdir()
        page = self.open_page()
        session = page.client.session
        store = self.window.store
        store.unique(session)
        store.save()
        home = page.right.folder
        for folder, server in [(local, False), (remote, True)]:
            tree = self.select_file(page, folder.name, remote=server)
            QTest.keyClick(tree, Qt.Key_Return)
            self.wait(lambda: not page.busy)
        expected = (str(local), "/каталог")
        self.assertEqual((page.left.folder, page.right.folder), expected)
        page.right.address.setText("/not-submitted")
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)

        def reopen():
            self.window.store = Store(store.path)
            manager = SessionManager(self.window.store)
            manager.rebuild(session.id)
            self.assertEqual(manager.fields["local"].text(), session.local)
            self.assertEqual(manager.fields["remote"].text(), session.remote)
            manager.fields["password"].setText(session.password)
            manager.login()
            opened = self.window.open_session(manager.session)
            self.wait(lambda: not opened.busy)
            return opened

        page = reopen()
        self.assertEqual((page.left.folder, page.right.folder), expected)
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)
        remote.rmdir()
        page = reopen()
        self.assertEqual((page.left.folder, page.right.folder), (str(local), home))
        self.window.close_tab(0)
        self.wait(lambda: not self.window.retiring)
        local.rmdir()
        page = reopen()
        self.assertEqual((page.left.folder, page.right.folder), (str(self.local), home))

    def test_proxy_routes(self):
        for kind in ("HTTP", "SOCKS4", "SOCKS5"):
            with self.subTest(proxy=kind), local_proxy(kind) as (settings, ports):
                self.window.settings = settings
                page = self.open_page(proxy="")
                client = page.client
                after_login = len(ports)  # SSH may reconnect after the first host-key prompt.
                target = "/" + kind + ".txt"
                data = os.urandom(16384)
                client.run(lambda ch: ch.putfo(BytesIO(data), target, file_size=len(data)))
                copy = BytesIO()
                client.run(lambda ch: ch.getfo(target, copy))
                self.assertEqual(copy.getvalue(), data)
                self.assertEqual(ports[0], client.session.port)
                if client.session.protocol == "SFTP":
                    self.assertEqual(ports, [client.session.port] * after_login)
                else:
                    # Listing, upload and download each require their own tunnel.
                    self.assertGreaterEqual(sum(p != client.session.port for p in ports), 3)
                self.window.close_tab(0)
                self.wait(lambda: not self.window.retiring)

    def select_file(self, page, name, remote=True):
        self.window.activateWindow()
        self.app.processEvents()
        tree = page.right.tree if remote else page.left.tree
        tree.setFocus()
        tree.setCurrentItem(tree.findItems(name, Qt.MatchExactly)[0])
        return tree

    def viewer(self, page):
        self.wait(lambda: not page.busy)
        return next(d for d in page.findChildren(ViewerDialog) if d.isVisible())

    def test_preview_and_permissions(self):
        target = self.remote / "файл 1.md"
        target.write_text("Привет!", encoding="utf-8")
        image = QImage(93, 57, QImage.Format_RGB32)
        image.fill(Qt.blue)
        self.assertTrue(image.save(str(self.remote / "image.png")))
        (self.remote / "folder").mkdir()
        page = self.open_page()
        tree = self.select_file(page, target.name)
        QTest.keyClick(tree, Qt.Key_F3)
        dialog = self.viewer(page)
        self.assertTrue(dialog.text.isReadOnly())
        self.assertEqual(dialog.text.toPlainText(), "Привет!")
        self.assertFalse(dialog.preview.local.exists())
        QTest.keyClick(dialog.text, Qt.Key_Escape)
        self.app.processEvents()
        tree = self.select_file(page, "image.png")
        QTest.keyClick(tree, Qt.Key_F3)
        dialog = self.viewer(page)
        self.assertEqual(dialog.preview.image.size(), image.size())
        self.assertFalse(dialog.preview.local.exists())
        self.assertIsNone(page.editor)
        dialog.close()
        for name, mode in [(target.name, 0o640), ("folder", 0o755)]:
            tree = self.select_file(page, name)
            QTest.keyClick(tree, Qt.Key_F9)
            self.wait(lambda: not page.busy)
            rights = self.app.activeModalWidget()
            self.assertIsInstance(rights, ChmodDialog)
            rights.octal.setText(f"{mode:04o}")
            rights.apply_button.click()
            self.wait(lambda: not page.busy)
            self.assertEqual(self.changes[-1], (self.remote / name, mode))
            self.assertEqual(tree.currentItem().text(3), stat.filemode(mode)[1:])
            if os.name == "posix":
                self.assertEqual(stat.S_IMODE((self.remote / name).stat().st_mode), mode)

    def test_live_settings(self):
        target = self.remote / "config.txt"
        target.write_bytes(b"untouched")
        page = self.open_page()
        tree = self.select_file(page, target.name)
        with patch("core.file_watcher.launch_editor") as launch:
            QTest.keyClick(tree, Qt.Key_F4)
            self.wait(lambda: launch.called)
            local = launch.call_args.args[0]

        def configure():
            dialog = self.app.activeModalWidget()
            if isinstance(dialog, SettingsDialog):
                dialog.action.setCurrentIndex(dialog.action.findData("view"))
                dialog.editor.setEditText('code --new-window "{file}"')
                dialog.upload.setChecked(False)
                dialog.accept()

        QTimer.singleShot(0, configure)
        self.window.configure(self.window)
        saved = Settings.load(self.window.settings_path)
        self.assertEqual(saved, Settings('code --new-window "{file}"', "view", False, 0))
        local.write_bytes(b"manual")
        self.wait(lambda: self.window.send.isVisible())
        self.assertEqual(target.read_bytes(), b"untouched")
        tree = self.select_file(page, target.name)
        pos = tree.visualItemRect(tree.currentItem()).center()
        QTest.mouseClick(tree.viewport(), Qt.LeftButton, pos=pos)
        QTest.mouseDClick(tree.viewport(), Qt.LeftButton, pos=pos)
        dialog = self.viewer(page)
        self.assertEqual(dialog.text.toPlainText(), "untouched")
        dialog.close()
        self.window.send.click()
        self.wait(lambda: not self.window.send.isVisible())
        self.assertEqual(target.read_bytes(), b"manual")
        page.apply_settings(Settings())
        local.write_bytes(b"auto")
        self.wait(lambda: target.read_bytes() == b"auto")


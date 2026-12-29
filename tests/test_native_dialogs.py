import json
import os
import posixpath
import stat
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import Mock, patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtWidgets import QApplication, QFileDialog, QMessageBox

from core.session_store import Session, Store
from ui.main_window import SessionTab
from ui.native_dialogs import decode_reply
from ui.session_manager import SessionManager


class NativeDialogs(unittest.TestCase):
    def test_cancel_and_explicit_zero_are_distinct(self):
        self.assertIsNone(decode_reply(b"null", "permissions"))
        self.assertEqual(decode_reply(b'{"mode":0}', "permissions"), (0,))
        for mode in [True, -1, 0o10000, "644", None]:
            with self.assertRaises(ValueError):
                decode_reply(json.dumps({"mode": mode}), "permissions")

    def test_one_way_import(self):
        row = dict(name="Сервер", folder="Work", host="example.org", user="dev",
                   protocol="SFTP", tls_mode="explicit", port=22, local="", remote="", key="id")

        def receive():
            return decode_reply(json.dumps({"sessions": [row], "skipped_ftps": 2}), "import")

        (profile,), skipped = receive()
        self.assertEqual((profile.name, profile.auth, profile.remember, skipped),
                         ("Сервер", "key", False, 2))
        self.assertNotEqual(profile.id, receive()[0][0].id)
        for key in ["id", "password", "passphrase", "proxy_password"]:
            row[key] = "unexpected"
            with self.assertRaises(ValueError):
                receive()
            del row[key]

    def test_invalid_reply_cannot_apply_a_change(self):
        for payload in [b"{}", b"[]", b"truncated", b'{"error":"broken"}']:
            with self.assertRaises(ValueError):
                decode_reply(payload, "permissions")

    def test_import_uses_existing_store_and_unique_names(self):
        app = QApplication.instance() or QApplication([])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sessions.json"
            manager = SessionManager(Store(path))
            self.addCleanup(manager.close)

            def receive(owner, request, accept):
                self.assertIs(owner, manager)
                self.assertEqual(request, {"dialog": "import", "path": "example.ini"})
                accept([Session(name="Сайт", folder="Работа/Web", host="example.org")], 1)
                return True

            with (patch.object(QFileDialog, "getOpenFileName", return_value=("example.ini", "")),
                  patch("ui.session_manager.open_native", side_effect=receive),
                  patch.object(QMessageBox, "information") as info):
                manager.import_ini()
                manager.import_ini()
            self.assertIn("неизвестным режимом FTPS: 1", info.call_args.args[2])
            saved = Store(path)
            self.assertEqual(saved.folders, {"Работа", "Работа/Web"})
            self.assertEqual([s.name for s in saved.sessions.values()], ["Сайт", "Сайт (2)"])

    def test_permissions_use_original_target_only_after_confirmation(self):
        channel = Mock()
        channel.lstat.return_value = SimpleNamespace(st_mode=stat.S_IFREG | 0o644)
        pane = Mock(remote=True, path=posixpath, folder="/srv")
        pane.tree.currentItem.return_value.entry = SimpleNamespace(
            name="index.html", mode=stat.S_IFREG, directory=False)
        jobs = []
        tab = SimpleNamespace(enqueue=jobs.append, client=SimpleNamespace(run=lambda fn: fn(channel)))
        with patch("ui.main_window.open_native", return_value=True) as dialog:
            SessionTab.chmod(tab, pane)
            read = jobs.pop()
            read.done(read.work())
        _, request, accept = dialog.call_args.args
        self.assertEqual(request, {"dialog": "permissions", "path": "/srv/index.html", "mode": 0o644})
        channel.chmod.assert_not_called()
        self.assertFalse(jobs)
        pane.folder = "/other"
        accept(0)
        apply = jobs.pop()
        apply.done(apply.work())
        channel.chmod.assert_called_once_with("/srv/index.html", 0)
        pane.update_permissions.assert_called_with("/srv/index.html", 0)

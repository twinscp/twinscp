"""Run with TWINSCP_TEST_NATIVE pointing to the built binary for Qt/IPC tests."""
import json
import os
import tempfile
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtWidgets import QApplication, QMessageBox

from core.session_store import Session, Store
from core.settings import ConnectionDefaults, Settings
from ui.native_manager import Credentials
from ui.native_storage import NativeStore, read_settings, write_settings
from ui.settings_dialog import SettingsDialog, load_preferences


class CredentialTests(unittest.TestCase):
    def setUp(self):
        self.ring = self.enterContext(patch("ui.native_manager.keyring"))
        self.ring.get_password.return_value = None
        self.cache = {}
        self.service = Credentials(self.cache)

    def test_only_selected_secret_is_saved(self):
        values = dict(password="", passphrase="phrase", proxy_password="temporary")
        self.service.prepare([dict(id="abc", remember=True, old=False, secrets=values)])
        self.ring.set_password.assert_called_once_with("twinscp", "abc", "phrase")
        self.service.commit()
        self.assertEqual(self.cache["abc"], {"proxy_password": "temporary"})
        self.ring.get_password.return_value = "phrase"
        self.assertEqual(self.service.read("abc", "key", True),
                         {"passphrase": "phrase", "proxy_password": "temporary"})
        self.service.prepare([dict(id="abc", old=True)])
        self.ring.delete_password.assert_called_once_with("twinscp", "abc")
        self.service.commit()
        self.assertFalse(self.cache)

    def test_rollback_new_password_on_disk_error(self):
        self.service.prepare([dict(id="new", remember=True, old=False,
                                   secrets=dict(password="value", passphrase=""))])
        self.service.rollback()
        self.ring.delete_password.assert_called_once_with("twinscp", "new")
        self.assertFalse(self.cache)

    def test_failed_folder_deletion_restores_previous_secrets(self):
        self.ring.get_password.side_effect = ["first", OSError("locked")]
        with self.assertRaises(OSError):
            self.service.prepare([dict(id="a", old=True), dict(id="b", old=True)])
        self.ring.set_password.assert_called_once_with("twinscp", "a", "first")


@unittest.skipUnless(os.environ.get("TWINSCP_TEST_NATIVE"), "Rust executable not requested")
class StorageInterop(unittest.TestCase):
    def setUp(self):
        self.app = QApplication.instance() or QApplication([])
        previous = self.app.property("nativeDialogs")
        self.app.setProperty("nativeDialogs", str(Path(os.environ["TWINSCP_TEST_NATIVE"]).resolve()))
        self.addCleanup(self.app.setProperty, "nativeDialogs", previous)
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory())) / "Профили"
        self.path = self.root / "settings.json"

    def test_settings_round_trip(self):
        original = Settings(defaults=ConnectionDefaults(protocol="FTPS", tls_mode="implicit",
                            remember_folders=False, user="Тест"), natural_sort=True,
                            font_size=16, tab_width=4, editor="code", swap_panels=True,
                            proxy="HTTP", proxy_host="proxy.invalid", proxy_user="user")
        original.save(self.path)
        self.assertEqual(read_settings(self.path), original)
        updated = replace(original, wrap_text=True, auto_upload=False, proxy_password="in-memory")
        write_settings(self.path, updated)
        self.assertNotIn("in-memory", self.path.read_text("utf8"))
        self.assertEqual(Settings.load(self.path), replace(updated, proxy_password=""))

    def test_settings_dialog_and_keyring_rollback(self):
        with patch("ui.settings_dialog.keyring") as ring, patch.object(QMessageBox, "warning") as warn:
            dialog = SettingsDialog(load_preferences(self.path, None), self.path)
            self.addCleanup(dialog.close)
            dialog.user.setText("test")
            dialog.swap.setChecked(True)
            dialog.accept()
            warn.assert_not_called()
            self.assertTrue(Settings.load(self.path).swap_panels)
            self.assertEqual(read_settings(self.path).defaults.user, "test")
            second = SettingsDialog(Settings(), self.path)
            self.addCleanup(second.close)
            second.proxy.setCurrentIndex(second.proxy.findData("HTTP"))
            second.proxy_host.setText("proxy.invalid")
            second.proxy_user.setText("user")
            second.proxy_password.setText("temporary")
            second.remember.setChecked(True)
            self.path.write_text("{", encoding="utf8")
            second.accept()
            warn.assert_called()
            ring.set_password.assert_called_once()
            ring.delete_password.assert_called_once()
            self.assertEqual(self.path.read_text("utf8"), "{")

    def test_close_tab_does_not_overwrite_newer_profile(self):
        path = self.root / "sessions.json"
        store = Store(path)
        row = Session(name="site", host="example.org", remote="/old")
        store.unique(row)
        store.save()
        tabs = NativeStore(path)
        store.sessions[row.id] = replace(row, name="renamed", remote="/new")
        store.save()
        tabs.remember_folders(row, "/local", "/old/server")
        tabs.save()
        saved = Store(path).sessions[row.id]
        self.assertEqual((saved.name, saved.remote, saved.last_local, saved.last_remote),
                         ("renamed", "/new", "/local", ""))
        path.write_text(json.dumps({"sessions": []}), encoding="utf8")
        tabs.remember_folders(row, "/new", "/remote")
        tabs.save()
        self.assertFalse(Store(path).sessions)

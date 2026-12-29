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
from ui.native_storage import NativeStore, edit_preferences, load_preferences, read_settings, write_settings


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

    def test_preferences_startup_and_invalid_file(self):
        original = Settings(swap_panels=True, proxy="HTTP", proxy_host="proxy.invalid",
                            proxy_user="user", proxy_password="memory only")
        original.save(self.path)
        with patch.object(QMessageBox, "warning") as warn:
            self.assertEqual(load_preferences(self.path, None), replace(original, proxy_password=""))
            warn.assert_not_called()
        self.path.write_text("{", encoding="utf8")
        with self.assertRaises(OSError):
            load_preferences(self.path, None)
        self.assertEqual(self.path.read_text("utf8"), "{")

    def test_preferences_cancel_keeps_temporary_password_and_draft(self):
        prefs = Settings(proxy="HTTP", proxy_host="proxy.invalid", proxy_password="temporary")
        with patch("ui.native_storage._call", return_value=None) as request:
            self.assertIsNone(edit_preferences(self.path, prefs, True))
        mode, params = request.call_args.args
        self.assertEqual(mode, "--preferences")
        self.assertTrue(params["proxy"])
        self.assertEqual(params["settings"]["proxy_password"], "temporary")
        self.assertFalse(self.path.exists())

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

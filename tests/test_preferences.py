import os
import socket
import stat
import tempfile
import threading
import time
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtCore import QCoreApplication, QEvent, QThreadPool
from PySide6.QtWidgets import QApplication, QPlainTextEdit, QMessageBox

from core.client import create_client
from core.session_store import Session, Store
from core.settings import ConnectionDefaults, Settings
from core.sftp_client import Entry
from tests.proxy_server import local_proxy
from ui.commander_pane import CommanderPane
from ui.session_manager import SessionManager
from ui.settings_dialog import SettingsDialog, load_preferences
from ui.viewer_dialog import ViewerDialog, load_preview


class Preferences(unittest.TestCase):
    def setUp(self):
        self.app = QApplication.instance() or QApplication([])
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.path = self.root / "settings.json"
        self.store = Store(self.root / "sessions.json")
        self.warning = self.enterContext(patch.object(QMessageBox, "warning"))

    def test_sections_and_persistence(self):
        dialog = SettingsDialog(Settings(), self.path)
        dialog.show()
        self.assertEqual(dialog.nav.count(), 6)
        for i in range(dialog.nav.count()):
            dialog.nav.setCurrentRow(i)
            self.app.processEvents()
            self.assertEqual(dialog.pages.currentIndex(), i)
        dialog.protocol.setCurrentText("FTPS")
        dialog.tls.setCurrentIndex(dialog.tls.findData("implicit"))
        self.assertIn("990", dialog.port.specialValueText())
        dialog.user.setText("test")
        dialog.remote.setText("/work")
        self.assertTrue(dialog.remember_folders.isChecked())
        dialog.remember_folders.click()
        dialog.channels.setValue(7)
        dialog.timeout.setValue(46)
        dialog.hidden.setChecked(True)
        dialog.swap.setChecked(True)
        dialog.natural.setChecked(True)
        dialog.folders.setChecked(True)
        dialog.size_format.setCurrentIndex(1)
        dialog.font_size.setValue(14)
        dialog.tab_width.setValue(4)
        dialog.wrap.setChecked(True)
        dialog.scale.setCurrentIndex(1)
        dialog.auth.setCurrentIndex(dialog.auth.findData("key"))
        dialog.key.setText("id_ed25519")
        dialog.accept()
        self.warning.assert_not_called()
        saved = Settings.load(self.path)
        self.assertEqual(saved, dialog.settings)
        self.assertTrue(saved.size_in_bytes and not saved.fit_image)
        self.assertEqual(saved.defaults.session().port, 990)
        self.assertFalse(saved.defaults.remember_folders)
        manager = SessionManager(self.store)
        form = manager.editor
        self.assertEqual(form.protocol.currentText(), "FTPS")
        self.assertEqual((form.port.value(), form.channels.value(), form.timeout.value()), (990, 7, 46))
        self.assertEqual(form.fields["remote"].text(), "/work")
        self.assertFalse(form.remember_folders.isChecked())
        form.fields["host"].setText("test.local")
        self.assertEqual(manager.read().key, "")
        for protocol in ("SFTP", "SCP"):
            form.protocol.setCurrentText(protocol)
            s = manager.read()
            self.assertEqual((s.auth, s.key, s.port), ("key", "id_ed25519", 22))
            self.assertFalse(form.fields["key"].isHidden())
        manager.close()
        reopened = SettingsDialog(saved, self.path)
        self.assertEqual(reopened.values(), saved)
        reopened.load(Settings())
        self.assertTrue(reopened.remember_folders.isChecked())
        self.assertEqual(reopened.values(), Settings())
        reopened.reject()
        self.assertEqual(Settings.load(self.path), saved)

    def test_new_defaults_preserve_drafts_and_saved_profiles(self):
        saved = Session(name="existing", host="old", port=2222, user="admin")
        self.store.unique(saved)
        manager = SessionManager(self.store)
        defaults = ConnectionDefaults(protocol="FTP", local="D:/test", user="dev", remember_folders=False)
        manager.apply_settings(Settings(defaults=defaults))
        self.assertEqual(manager.port.value(), 21)
        self.assertFalse(manager.editor.remember_folders.isChecked())
        manager.fields["host"].setText("work")
        manager.apply_settings(Settings())
        self.assertEqual(manager.read().host, "work")
        self.assertEqual(manager.read().protocol, "FTP")
        self.assertFalse(manager.read().remember_folders)
        manager.rebuild(saved.id)
        manager.apply_settings(Settings(defaults=defaults))
        self.assertEqual(manager.read().port, 2222)
        self.assertTrue(manager.read().remember_folders)
        manager.new()
        self.assertEqual(manager.fields["user"].text(), "dev")
        self.assertEqual(manager.port.value(), 21)
        self.assertFalse(manager.editor.remember_folders.isChecked())
        manager.fields["host"].setText("new")
        manager.editor.remember_folders.click()
        manager.save()
        self.assertTrue(Store(self.store.path).sessions[manager.sid].remember_folders)
        manager.new()
        self.assertFalse(manager.editor.remember_folders.isChecked())
        manager.close()

    @patch("ui.settings_dialog.keyring")
    def test_proxy_credentials(self, ring):
        dialog = SettingsDialog(Settings(), self.path)
        dialog.proxy.setCurrentText("SOCKS5")
        dialog.accept()
        self.warning.assert_called_once()
        self.assertEqual(dialog.nav.currentRow(), dialog.proxy_index)
        self.assertFalse(self.path.exists())
        dialog.proxy_host.setText("proxy.local")
        dialog.proxy_password.setText("sensitive")
        dialog.proxy_user.setText("dev")
        dialog.remember.setChecked(True)
        dialog.accept()
        ring.set_password.assert_called_once()
        self.assertNotIn("sensitive", self.path.read_text("utf-8"))
        self.assertNotIn("sensitive", repr(dialog.settings))
        ring.get_password.return_value = "sensitive"
        prefs = load_preferences(self.path, None)
        self.assertEqual(prefs, dialog.settings)
        s = Session(name="host", host="server", proxy="")
        self.assertFalse(s.proxy_password)
        self.assertEqual(prefs.resolve_proxy(s).proxy_password, "sensitive")
        self.assertFalse(prefs.resolve_proxy(replace(s, proxy="direct")).proxy)
        own = replace(s, proxy="HTTP", proxy_host="elsewhere")
        self.assertIs(prefs.resolve_proxy(own), own)
        self.assertFalse(own.proxy_password)
        dialog = SettingsDialog(prefs, self.path)
        dialog.remember.setChecked(False)
        dialog.accept()
        ring.delete_password.assert_called_once()
        self.assertEqual(dialog.settings.proxy_password, "sensitive")
        self.assertFalse(Settings.load(self.path).proxy_password)

    def test_proxy_failure_does_not_fall_back(self):
        with local_proxy("HTTP") as (prefs, ports):
            for protocol in ("SFTP", "SCP", "FTP", "FTPS"):
                s = Session(host="127.0.0.1", protocol=protocol, use_config=False, proxy="")
                client = create_client(s, replace(prefs, proxy_password="wrong"))
                with self.assertRaisesRegex(OSError, "407"):
                    client.run(lambda ch: ch.normalize("."))
                client.close()
            self.assertEqual(ports, [])

    def wait_for_probe(self, dialog):
        deadline = time.monotonic() + 5
        while dialog.probe is not None:
            self.app.processEvents()
            self.assertLess(time.monotonic(), deadline)
            time.sleep(.005)

    @patch("ui.settings_dialog.keyring")
    def test_proxy_button_uses_unsaved_fields(self, ring):
        dialog = SettingsDialog(Settings(), self.path)
        dialog.nav.setCurrentRow(dialog.proxy_index)
        dialog.show()
        self.addCleanup(dialog.close)
        self.assertFalse(dialog.test_proxy.isEnabled())
        with socket.create_server(("127.0.0.1", 0)) as target:
            target.settimeout(3)
            for kind in ("HTTP", "SOCKS4", "SOCKS5"):
                with self.subTest(kind=kind), local_proxy(kind) as (prefs, ports):
                    dialog.proxy.setCurrentIndex(dialog.proxy.findData(kind))
                    dialog.proxy_host.setText(prefs.proxy_host)
                    dialog.proxy_port.setValue(prefs.proxy_port)
                    dialog.proxy_user.setText(prefs.proxy_user)
                    dialog.proxy_password.setText(prefs.proxy_password)
                    dialog.remember.setChecked(bool(prefs.proxy_password))
                    dialog.test_host.setText("127.0.0.1")
                    dialog.test_port.setValue(target.getsockname()[1])
                    dialog.test_proxy.click()
                    self.assertFalse(dialog.test_proxy.isEnabled())
                    self.wait_for_probe(dialog)
                    self.assertIn("Туннель открыт", dialog.test_result.text())
                    self.assertEqual(ports, [target.getsockname()[1]])
                    with target.accept()[0] as peer:
                        peer.settimeout(3)
                        self.assertEqual(peer.recv(1), b"")
                    self.assertTrue(dialog.test_proxy.isEnabled())
        self.warning.assert_not_called()
        self.assertEqual(ring.mock_calls, [])
        self.assertEqual(list(self.root.iterdir()), [])

    def test_proxy_button_errors_and_retry(self):
        with local_proxy("HTTP") as (prefs, ports):
            dialog = SettingsDialog(prefs, self.path)
            self.addCleanup(dialog.close)
            dialog.test_host.setText("https://example.com/")
            dialog.test_proxy.click()
            self.assertIsNone(dialog.probe)
            self.assertIn("без схемы", dialog.test_result.text())
            dialog.test_host.setText("127.0.0.1")
            dialog.proxy_password.setText("bad-password")
            dialog.test_proxy.click()
            self.wait_for_probe(dialog)
            self.assertIn("407", dialog.test_result.text())
            self.assertNotIn("bad-password", dialog.test_result.text())
            self.assertEqual(ports, [])
            dialog.proxy_password.setText("pass")
            self.assertFalse(dialog.test_result.text())
            self.assertTrue(dialog.test_proxy.isEnabled())
            dialog.proxy.setCurrentIndex(0)
            self.assertFalse(dialog.test_proxy.isEnabled())

    def test_proxy_probe_does_not_block_or_publish_stale_results(self):
        dialog = SettingsDialog(Settings(proxy="SOCKS5", proxy_host="proxy.local"), self.path)
        dialog.show()
        release = threading.Event()
        with patch("ui.settings_dialog.probe_proxy", side_effect=lambda *args: release.wait(3)) as probe:
            dialog.test_proxy.click()
            dialog.test_proxy.click()
            dialog.test_host.setText("other.local")
            release.set()
            self.wait_for_probe(dialog)
            probe.assert_called_once()
            self.assertEqual(probe.call_args.args[1:], ("example.com", 443))
            self.assertFalse(dialog.test_result.text())
            release.clear()
            dialog.test_proxy.click()
            dialog.reject()
            dialog.deleteLater()
            QCoreApplication.sendPostedEvents(None, QEvent.DeferredDelete)
            release.set()
            self.assertTrue(QThreadPool.globalInstance().waitForDone(4000))
            self.app.processEvents()

    def test_panel_and_viewer(self):
        pane = CommanderPane(True)
        entries = [Entry(name, stat.S_IFREG, 4096, 0) for name in ("file2", "file10", ".hidden")]
        pane.show_listing(("/", entries))
        tree = pane.tree
        self.assertEqual(tree.topLevelItem(0).text(0), "file10")
        tree.setCurrentItem(tree.topLevelItem(0))
        settings = Settings(natural_sort=True, size_in_bytes=True, show_hidden=True, wrap_text=True,
                            font_size=16, tab_width=4)
        pane.apply_settings(settings, True)
        self.assertEqual(tree.topLevelItemCount(), 3)
        self.assertEqual(tree.topLevelItem(1).text(0), "file2")
        self.assertEqual(tree.topLevelItem(1).text(1), "4096")
        self.assertEqual(pane.selected(), ["file10"])
        pane.close()
        local = self.root / "text"
        local.write_text("test")
        dialog = ViewerDialog(load_preview(str(local)), settings=settings)
        self.assertEqual(dialog.text.lineWrapMode(), QPlainTextEdit.WidgetWidth)
        self.assertEqual(dialog.text.font().pointSize(), 16)
        self.assertEqual(dialog.text.tabStopDistance(), dialog.text.fontMetrics().horizontalAdvance(" ") * 4)
        dialog.close()

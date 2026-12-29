import os
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtWidgets import QApplication, QInputDialog, QMessageBox

from core.session_store import Session, Store
from ui.session_manager import SessionManager


class Manager(unittest.TestCase):
    def test_global_proxy_checkbox(self):
        app = QApplication.instance() or QApplication([])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sessions.json"
            path.write_text('{"sessions":[{"id":"old","name":"Old","host":"server"}]}', encoding="utf-8")
            dialog = SessionManager(Store(path))
            form = dialog.editor
            self.assertFalse(form.use_global_proxy.isChecked())
            self.assertEqual(form.proxy.findData(""), -1)
            form.fields["host"].setText("test.example.org")
            self.assertEqual(dialog.read().proxy, "direct")
            form.proxy.setCurrentIndex(form.proxy.findData("HTTP"))
            form.proxy_port.setValue(3128)
            form.use_global_proxy.click()
            self.assertTrue(form.proxy.isHidden())
            self.assertTrue(form.proxy_details.isHidden())
            self.assertEqual(dialog.read().proxy, "")
            form.use_global_proxy.click()
            self.assertEqual(form.proxy_port.value(), 3128)
            self.assertFalse(form.proxy_details.isHidden())
            form.use_global_proxy.click()
            dialog.save()
            sid = dialog.sid
            dialog.close()

            dialog = SessionManager(Store(path))
            dialog.rebuild(sid)
            self.assertTrue(dialog.editor.use_global_proxy.isChecked())
            dialog.editor.use_global_proxy.click()
            dialog.save()
            self.assertEqual(Store(path).sessions[sid].proxy, "direct")
            dialog.rebuild("old")
            self.assertTrue(dialog.editor.use_global_proxy.isChecked())
            dialog.new()
            self.assertFalse(dialog.editor.use_global_proxy.isChecked())
            dialog.close()

    def test_remember_folders_checkbox(self):
        app = QApplication.instance() or QApplication([])
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sessions.json"
            path.write_text('{"sessions":[{"id":"old","name":"Project","host":"server",'
                            '"last_local":"/docs","last_remote":"/www/docs"}]}', encoding="utf-8")
            store = Store(path)
            dialog = SessionManager(store)
            check = dialog.editor.remember_folders
            self.assertTrue(check.isChecked())
            dialog.rebuild("old")
            self.assertTrue(check.isChecked())
            active = dialog.read()
            self.assertEqual(store.last_folders(active), ("/docs", "/www/docs"))

            check.click()
            self.assertEqual(store.last_folders(dialog.read()), ("", ""))
            dialog.save()
            self.assertFalse(store.remember_folders(active, "/other", "/www/other"))
            dialog.close()

            store = Store(path)
            saved = store.sessions["old"]
            self.assertEqual((saved.last_local, saved.last_remote), ("", ""))
            dialog = SessionManager(store)
            dialog.rebuild("old")
            self.assertFalse(dialog.editor.remember_folders.isChecked())
            self.assertFalse(store.remember_folders(dialog.read(), "/other", "/www/other"))
            dialog.editor.remember_folders.click()
            dialog.save()
            self.assertTrue(store.remember_folders(dialog.read(), "/new", "/www/new"))
            store.save()
            self.assertEqual(Store(path).last_folders(dialog.read()), ("/new", "/www/new"))
            dialog.close()

    def test_edit_preserves_or_resets_folder_history(self):
        app = QApplication.instance() or QApplication([])
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "sessions.json")
            profile = Session(name="Project", host="server", local="~", remote="/www")
            store.unique(profile)
            store.remember_folders(profile, "/local/docs", "/www/docs")
            store.save()
            dialog = SessionManager(store)
            dialog.rebuild(profile.id)
            dialog.fields["name"].setText("Renamed")
            dialog.save()
            self.assertEqual(Store(store.path).last_folders(profile), ("/local/docs", "/www/docs"))
            dialog.copy()
            clone = store.sessions[dialog.sid]
            self.assertEqual(store.last_folders(clone), ("", ""))
            dialog.rebuild(profile.id)
            dialog.fields["remote"].setText("/public")
            dialog.save()
            updated = store.sessions[profile.id]
            self.assertEqual(store.last_folders(updated), ("/local/docs", ""))
            store.remember_folders(profile, "/new", "/www/old-tab")
            self.assertEqual(store.last_folders(updated), ("/new", ""))
            dialog.fields["host"].setText("another-server")
            dialog.save()
            self.assertFalse(store.remember_folders(profile, "/old", "/old"))
            self.assertEqual(store.last_folders(store.sessions[profile.id]), ("", ""))
            dialog.close()

    @patch("ui.session_manager.keyring")
    def test_settings(self, ring):
        app = QApplication.instance() or QApplication([])
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "sessions.json")
            dlg = SessionManager(store)
            dlg.show()
            app.processEvents()
            form = dlg.editor
            dlg.fields["host"].setText("example.org")
            dlg.fields["password"].setText("unused")
            form.config.setChecked(False)
            form.auth.setCurrentIndex(form.auth.findData("agent"))
            self.assertTrue(form.config.isChecked())
            self.assertFalse(form.config.isEnabled())
            self.assertTrue(dlg.fields["password"].isHidden())
            self.assertTrue(dlg.fields["key"].isHidden())
            form.auth.setCurrentIndex(form.auth.findData("key"))
            self.assertFalse(form.config.isChecked())
            self.assertFalse(dlg.fields["passphrase"].isHidden())
            dlg.fields["key"].setText("id_ed25519")
            dlg.fields["passphrase"].setText("private-secret")
            form.saved["passphrase"].setChecked(True)
            self.assertEqual(form.channels.value(), 5)
            form.channels.setValue(7)
            form.interval.setValue(60)
            form.proxy.setCurrentIndex(form.proxy.findData("SOCKS5"))
            dlg.fields["proxy_host"].setText("proxy.example.org")
            dlg.fields["proxy_password"].setText("proxy-secret")
            ring.get_password.return_value = "private-secret"
            dlg.save()
            ring.set_password.assert_called_once_with("twinscp", dlg.sid, "private-secret")
            self.assertNotIn("secret", store.path.read_text("utf8"))
            s = Store(store.path).sessions[dlg.sid]
            self.assertEqual((s.auth, s.keepalive, s.proxy), ("key", 60, "SOCKS5"))
            self.assertEqual(s.max_channels, 7)
            self.assertFalse(s.password or s.passphrase or s.proxy_password)
            form.saved["passphrase"].setChecked(False)
            dlg.save()
            ring.delete_password.assert_called_once_with("twinscp", dlg.sid)
            dlg.close()

    def test_edit(self):
        app = QApplication.instance() or QApplication([])
        with tempfile.TemporaryDirectory() as tmp:
            store = Store(Path(tmp) / "sessions.json")
            dlg = SessionManager(store)
            dlg.show()
            app.processEvents()
            with patch.object(QInputDialog, "getText", side_effect=[("Work", True), ("Web", True)]):
                dlg.folder_action(False)
                dlg.folder_action(False)
            dlg.new()
            dlg.fields["host"].setText("example.org")
            dlg.fields["password"].setText("secret")
            dlg.save()
            self.assertEqual(store.sessions[dlg.sid].folder, "Work/Web")
            dlg.copy()
            self.assertEqual(len(store.sessions), 2)
            dlg.folder.setCurrentIndex(0)
            dlg.fields["name"].setText("Root")
            dlg.save()
            self.assertEqual(store.sessions[dlg.sid].folder, "")
            dlg.search.setText("root")
            self.assertTrue(dlg.tree.topLevelItem(0).isHidden())
            with patch.object(QMessageBox, "question", return_value=QMessageBox.Yes):
                dlg.delete()
            self.assertEqual(len(Store(store.path).sessions), 1)
            dlg.close()

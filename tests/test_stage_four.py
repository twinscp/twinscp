import base64
import json
import os
import tempfile
import time
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtCore import QPoint, QPointF, Qt
from PySide6.QtGui import QImage, QWheelEvent
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QPushButton

from core.settings import Settings, expire_copies
from ui.chmod_dialog import ChmodDialog
from ui.viewer_dialog import ViewerDialog, load_preview, PAGE_LENGTH


class LocalFeatures(unittest.TestCase):
    def setUp(self):
        self.app = QApplication.instance() or QApplication([])
        self.root = Path(self.enterContext(tempfile.TemporaryDirectory()))

    def test_formats(self):
        source = QImage(32, 32, QImage.Format_RGB32)
        source.fill(Qt.green)
        for ext in ("png", "jpg", "jpeg", "webp", "bmp", "ico", "gif", "svg"):
            with self.subTest(ext=ext):
                path = self.root / ("test." + ext)
                if ext == "gif":
                    path.write_bytes(base64.b64decode("R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw=="))
                elif ext == "svg":
                    path.write_text('<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32">'
                                    '<circle cx="16" cy="16" r="13"/></svg>')
                else:
                    self.assertTrue(source.save(str(path)))
                preview = load_preview(str(path))
                self.assertEqual(preview.image.width(), 1 if ext == "gif" else 32)
                self.assertFalse(preview.text)
                channel = SimpleNamespace(getfo=lambda src, out: out.write(path.read_bytes()))
                remote = load_preview("/test." + ext, SimpleNamespace(run=lambda op: op(channel)))
                self.assertEqual(remote.image.size(), preview.image.size())
                self.assertFalse(remote.local.exists())
        bad = self.root / "bad.PNG"
        bad.write_text("invalid")
        with self.assertRaisesRegex(ValueError, "изображение"):
            load_preview(str(bad))

    def test_bad_remote_image_releases_snapshot(self):
        channel = SimpleNamespace(getfo=lambda src, out: out.write(b"invalid"))
        with patch("ui.viewer_dialog.temp_root", return_value=self.root):
            with self.assertRaisesRegex(ValueError, "изображение"):
                load_preview("/broken.PNG", SimpleNamespace(run=lambda op: op(channel)))
        self.assertEqual(list(self.root.iterdir()), [])

    def test_zoom(self):
        image = QImage(64, 32, QImage.Format_RGB32)
        image.fill(Qt.red)
        path = self.root / "image.png"
        self.assertTrue(image.save(str(path)))
        dlg = ViewerDialog(load_preview(str(path)))
        dlg.show()
        self.app.processEvents()
        controls = {b.text(): b for b in dlg.findChildren(QPushButton)}
        controls["100%"].click()
        self.assertAlmostEqual(dlg.view.transform().m11(), 1)
        event = QWheelEvent(QPointF(30, 30), QPointF(30, 30), QPoint(), QPoint(0, 120),
                            Qt.NoButton, Qt.NoModifier, Qt.NoScrollPhase, False)
        self.app.sendEvent(dlg.view.viewport(), event)
        self.assertGreater(dlg.view.transform().m11(), 1)
        controls["По размеру окна"].click()
        self.assertTrue(dlg.view.fitting)
        self.assertIn("64 × 32", dlg.info.text())
        QTest.keyClick(dlg.view, Qt.Key_Escape)
        self.assertFalse(dlg.isVisible())

    def test_text_paging(self):
        for encoding in ("utf-8-sig", "utf-16", "cp1251"):
            with self.subTest(encoding=encoding):
                path = self.root / "текст.unknown"
                first = "я" * PAGE_LENGTH
                path.write_text(first + "конец", encoding=encoding)
                dialog = ViewerDialog(load_preview(str(path)))
                self.assertEqual(dialog.text.toPlainText(), first)
                dialog.next.click()
                self.assertEqual(dialog.text.toPlainText(), "конец")
                dialog.previous.click()
                self.assertEqual(dialog.text.toPlainText(), first)
                dialog.close()

    def test_chmod_editor(self):
        dialog = ChmodDialog("/test", 0o4755)
        self.assertEqual(dialog.octal.text(), "4755")
        dialog.checks[0o001].click()
        self.assertEqual(dialog.octal.text(), "4754")
        dialog.octal.setText("644")
        self.assertEqual(dialog.symbolic.text(), "rw-r--r--")
        self.assertFalse(dialog.checks[0o010].isChecked())
        dialog.octal.setText("8888")
        self.assertFalse(dialog.apply_button.isEnabled())
        unknown = ChmodDialog("/test", None)
        self.assertFalse(unknown.apply_button.isEnabled())
        unknown.octal.setText("0000")
        self.assertTrue(unknown.apply_button.isEnabled())
        self.assertEqual(unknown.mode, 0)
        unknown.close()
        dialog.close()

    def test_settings_storage(self):
        location = self.root / "settings.json"
        location.write_text('{"editor":"gedit","extra":42}')
        self.assertEqual(Settings.load(location), Settings(editor="gedit"))
        prefs = Settings("code", "view", False, 3)
        prefs.save(location)
        self.assertEqual(Settings.load(location), prefs)
        self.assertEqual(json.loads(location.read_text())["extra"], 42)
        with self.assertRaises(ValueError):
            Settings(retention_days=-1)

    def test_cleanup_only_expired_marked_folders(self):
        old = time.time() - 3 * 86400
        for name in ["edit-expired", "edit-recent", "edit-unsent", "unrelated"]:
            folder = self.root / name
            folder.mkdir()
            if name != "edit-unsent":
                marker = folder / ".synced"
                marker.touch()
                if name != "edit-recent":
                    os.utime(marker, (old, old))
        with patch("core.settings.temp_root", return_value=self.root):
            expire_copies(2)
            self.assertFalse((self.root / "edit-expired").exists())
            self.assertTrue((self.root / "edit-recent").is_dir())
            expire_copies(0)
            self.assertEqual({p.name for p in self.root.iterdir()}, {"unrelated", "edit-unsent"})


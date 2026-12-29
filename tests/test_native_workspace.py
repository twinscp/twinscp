"""Qt Quick workspace and job bridge against a temporary explicit FTPS server."""
import os
import sys
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

from tests.test_ftp import FTPFixture
from PySide6.QtWidgets import QApplication

from core.session_store import Store
from ui.native_storage import NativeStore
from ui.native_workspace import WorkspaceHost


@unittest.skipUnless(os.environ.get("TWINSCP_TEST_NATIVE"), "Rust executable not requested")
class NativeWorkspace(FTPFixture):
    tls_mode = "explicit"

    def setUp(self):
        super().setUp()
        self.window.hide()
        previous = self.app.property("nativeDialogs")
        self.app.setProperty("nativeDialogs", str(Path(os.environ["TWINSCP_TEST_NATIVE"]).resolve()))
        self.addCleanup(self.app.setProperty, "nativeDialogs", previous)
        self.exit = self.enterContext(patch.object(QApplication, "exit"))
        self.store.unique(self.session)
        self.store.save()
        self.root = self.local.parent
        self.enterContext(patch.dict(os.environ, TMP=str(self.root), TEMP=str(self.root), TMPDIR=str(self.root)))
        self.host = WorkspaceHost(NativeStore(self.store.path))
        self.marker = self.root / "editor path"
        script = self.root / "test editor.py"
        script.write_text(
            "from pathlib import Path\nimport sys\n"
            "out = Path(sys.argv[1])\n"
            "out.with_suffix('.tmp').write_text(sys.argv[2], encoding='utf8')\n"
            "out.with_suffix('.tmp').replace(out)\n", encoding="utf8")
        command = f'"{sys.executable}" "{script}" "{self.marker}" "{{file}}"'
        self.host.settings = replace(self.host.settings, editor=command)
        self.host.manager = lambda: self.host.open_session(self.session)
        self.addCleanup(self.stop_workspace)

    def start_workspace(self):
        self.host.start()
        self.wait(lambda: 1 in self.host.pages and not self.host.pages[1].busy)
        return self.host.pages[1]

    def stop_workspace(self):
        if not self.host.exiting:
            self.host.shutdown(list(self.host.pages))
        self.wait(lambda: self.host.disconnected and not self.host.retiring)
        self.app.removeEventFilter(self.host)
        self.host.deleteLater()
        self.exit.assert_called_once_with(0)

    @staticmethod
    def action(page, pane, key, name):
        i = next(i for i, entry in enumerate(pane.entries) if entry.name == name)
        other = page.left if pane.remote else page.right
        return dict(op="action", key=key, tab=page.tab, remote=pane.remote,
                    revision=pane.revision, destination=other.revision,
                    selection=dict(current=i, selected=[i]))

    def test_preferences_apply_to_live_tabs_and_keep_manager_modal(self):
        page = self.start_workspace()
        original = self.host.settings
        self.host.block(self, True)
        with patch("ui.native_workspace.edit_preferences", return_value=None) as dialog:
            self.assertFalse(self.host.configure(self.host, proxy=True))
            dialog.assert_called_once_with(self.host.settings_path, original, True)
        self.assertIs(self.host.settings, original)
        self.assertEqual(self.host.blockers, {self})
        self.host.block(self, False)
        updated = replace(original, wrap_text=True, auto_upload=False, swap_panels=True)
        with patch("ui.native_workspace.edit_preferences", return_value=updated):
            self.assertTrue(self.host.configure(self.host))
        self.assertFalse(self.host.blockers)
        self.assertIs(page.settings, updated)
        self.assertFalse(page.editor_options()["auto_upload"])

    def test_copy_both_ways_and_reject_stale_operations(self):
        source = self.local / "загрузка.txt"
        source.write_bytes(b"upload")
        target = self.remote / "download.txt"
        target.write_bytes(b"download")
        page = self.start_workspace()
        stale = self.action(page, page.right, 8, target.name)
        copy = self.action(page, page.left, 5, source.name)
        self.host.handle(copy)
        self.wait(lambda: not page.busy)
        self.assertEqual((self.remote / source.name).read_bytes(), source.read_bytes())
        self.host.handle(dict(stale, confirmed=True))
        self.host.handle(copy)
        self.assertFalse(page.busy)
        self.assertTrue(target.exists())
        self.host.handle(self.action(page, page.right, 5, target.name))
        self.wait(lambda: not page.busy)
        self.assertEqual((self.local / target.name).read_bytes(), target.read_bytes())

    def edit(self, page, name, remote=True):
        self.marker.unlink(missing_ok=True)
        self.host.handle(self.action(page, page.right if remote else page.left, 4, name))
        self.wait(self.marker.exists)
        return Path(self.marker.read_text(encoding="utf8"))

    def test_local_editor_and_remote_reopen(self):
        target = self.local / "имя файла & test.txt"
        target.write_bytes(b"local")
        other = self.remote / target.name
        other.write_bytes(b"remote")
        page = self.start_workspace()
        self.assertEqual(self.edit(page, target.name, False), target)
        local = self.edit(page, other.name)
        self.assertEqual(local.read_bytes(), b"remote")
        self.assertEqual(self.edit(page, other.name), local)
        self.assertEqual(self.handler.commands.count("RETR"), 1)
        self.assertEqual(target.read_bytes(), b"local")

    def test_remote_preview_opens_in_qml_and_releases_snapshot(self):
        target = self.remote / "просмотр.txt"
        target.write_text("Пример", encoding="cp1251")
        page = self.start_workspace()
        with patch.object(self.host, "send", wraps=self.host.send) as sent:
            self.host.handle(self.action(page, page.right, 3, target.name))
            self.wait(lambda: not page.busy)
            data = next(c.kwargs for c in sent.call_args_list if c.args == ("preview",))
            self.assertEqual(data["path"], "/" + target.name)
            self.wait(lambda: not Path(data["local"]).exists())
            self.assertEqual(self.handler.commands.count("RETR"), 1)
        self.assertFalse(page.editor)
        self.assertFalse(page.editing)

    def test_atomic_save_and_final_pass(self):
        target = self.remote / "edited.txt"
        target.write_bytes(b"before")
        page = self.start_workspace()
        local = self.edit(page, target.name)
        saved = local.stat()
        temp = local.with_suffix(".tmp")
        for revision in [b"draft!"] * 9 + [b"atomic"]:
            temp.write_bytes(revision)
            os.utime(temp, ns=(saved.st_atime_ns, saved.st_mtime_ns))
            temp.replace(local)
        self.wait(lambda: target.exists() and target.read_bytes() == b"atomic")
        local.write_bytes(b"latest")
        os.utime(local, ns=(saved.st_atime_ns, saved.st_mtime_ns))
        self.host.retire(page.tab)
        self.wait(lambda: not self.host.retiring)
        self.assertEqual(target.read_bytes(), b"latest")
        self.assertFalse(local.exists())

    def test_error_keeps_working_copy(self):
        target = self.remote / "protected.txt"
        target.write_bytes(b"remote")
        page = self.start_workspace()
        page.edit_error.disconnect(self.host.edit_error)
        errors = []
        page.edit_error.connect(errors.append)
        local = self.edit(page, target.name)
        target.unlink()
        target.mkdir()
        local.write_bytes(b"recover this")
        self.wait(lambda: page.unsent and errors)
        self.assertIn(str(local), errors[0])
        self.assertEqual(self.edit(page, target.name), local)
        self.host.retire(page.tab)
        self.wait(lambda: not self.host.retiring)
        self.assertEqual(len(errors), 1)
        self.assertEqual(local.read_bytes(), b"recover this")
        self.assertTrue(target.is_dir())

    def test_close_with_synced_and_unsent_copies(self):
        for name in ("clean.txt", "dirty.txt"):
            (self.remote / name).write_bytes(b"before")
        page = self.start_workspace()
        page.apply_settings(replace(page.settings, auto_upload=False, retention_days=2))
        clean = self.edit(page, "clean.txt")
        dirty = self.edit(page, "dirty.txt")
        dirty.write_bytes(b"do not delete")
        self.wait(lambda: page.unsent)
        page.apply_settings(replace(page.settings, auto_upload=True))
        with patch.object(self.host, "notice") as notice:
            self.host.retire(page.tab)
            self.wait(lambda: not self.host.retiring)
            self.assertIn(str(dirty), notice.call_args.args[1])
            self.assertNotIn(str(clean), notice.call_args.args[1])
        self.assertEqual(dirty.read_bytes(), b"do not delete")
        self.assertEqual((self.remote / dirty.name).read_bytes(), b"before")
        self.assertTrue(clean.is_file())
        root = dirty.parent.parent
        self.assertTrue((root / (".synced-" + clean.parent.name)).exists())
        self.assertFalse((root / ".synced").exists())

    def test_manual_upload(self):
        target = self.remote / "manual.txt"
        target.write_bytes(b"before")
        page = self.start_workspace()
        page.apply_settings(replace(page.settings, auto_upload=False))
        local = self.edit(page, target.name)
        local.write_bytes(b"after")
        self.wait(lambda: page.unsent)
        self.assertEqual(page.status_message, "Не отправлено файлов: 1")
        self.assertEqual(target.read_bytes(), b"before")
        self.host.handle(dict(op="upload", tab=page.tab))
        self.wait(lambda: not page.unsent)
        self.assertEqual(target.read_bytes(), b"after")

    def test_edit_in_background_and_restore_active_folders(self):
        target = self.remote / "edit.txt"
        target.write_bytes(b"original")
        (self.remote / "work").mkdir()
        first = self.start_workspace()
        local = self.edit(first, target.name)
        second = self.host.open_session(self.session)
        self.wait(lambda: not second.busy)
        self.host.handle(dict(op="navigate", tab=second.tab, remote=True, kind="address",
                              text="work", revision=second.right.revision))
        self.wait(lambda: not second.busy)
        self.assertEqual(second.right.folder, "/work")
        local.write_bytes(b"changed")
        self.wait(lambda: target.exists() and target.read_bytes() == b"changed")
        self.wait(lambda: next(e for e in first.right.entries if e.name == target.name).size == 7)
        self.host.handle(dict(op="exit", order=[first.tab, second.tab]))
        self.wait(lambda: self.host.disconnected and not self.host.retiring)
        saved = Store(self.store.path).sessions[self.session.id]
        self.assertEqual(saved.last_remote, "/work")
        self.assertEqual(Path(saved.last_local), self.local)

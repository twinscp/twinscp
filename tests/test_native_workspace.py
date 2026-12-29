"""Qt Quick workspace and job bridge against a temporary explicit FTPS server."""
import os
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
        self.host = WorkspaceHost(NativeStore(self.store.path))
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

    def edit(self, page, name):
        with patch("core.file_watcher.launch_editor") as launch:
            self.host.handle(self.action(page, page.right, 4, name))
            self.wait(lambda: launch.called)
            return launch.call_args.args[0]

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

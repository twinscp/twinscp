import logging
import os
import ssl
import ftplib
import tempfile
import threading
import time
import unittest
from dataclasses import replace
from pathlib import Path
from unittest.mock import patch

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
from PySide6.QtCore import Qt
from PySide6.QtTest import QTest
from PySide6.QtWidgets import QApplication, QInputDialog, QMessageBox
from pyftpdlib.authorizers import DummyAuthorizer
from pyftpdlib.handlers import FTPHandler, TLS_FTPHandler
import trustme
from pyftpdlib.ioloop import IOLoop
from pyftpdlib.servers import FTPServer

from core.ftp_client import FTPClient, parse_list
from core.session_store import Session, Store, read_ini
from core.transfers import copy_batch
from ui.main_window import MainWindow
from ui.session_manager import SessionManager
from tests.stage_four import StageFour
from tests.proxy_server import local_proxy


class FTPFixture(unittest.TestCase):
    tls_mode = None

    def setUp(self):
        self.app = QApplication.instance() or QApplication([])
        root = Path(self.enterContext(tempfile.TemporaryDirectory())).resolve()
        self.remote, self.local = root / "remote", root / "local"
        self.local.mkdir()
        self.remote.mkdir()
        self.store = Store(root / "sessions.json")
        self.warning = self.enterContext(patch.object(QMessageBox, "warning"))
        self.info = self.enterContext(patch.object(QMessageBox, "information"))
        self.enterContext(patch.object(QMessageBox, "question", return_value=QMessageBox.Yes))
        self.enterContext(patch.object(logging.getLogger("pyftpdlib"), "disabled", True))

        class Handler(TLS_FTPHandler if self.tls_mode else FTPHandler):
            authorizer = DummyAuthorizer()
            auth_failed_timeout = 0
            commands = []
            changes = []

            def ftp_SITE_CHMOD(self, path, mode):
                result = super().ftp_SITE_CHMOD(path, mode)
                if result:
                    self.changes.append((Path(path), int(mode, 8)))
                return result

            def process_command(self, cmd, *args, **kwargs):
                self.commands.append(cmd)
                super().process_command(cmd, *args, **kwargs)

        if self.tls_mode:
            ca = trustme.CA()
            cert = ca.issue_cert("127.0.0.1")
            ca.cert_pem.write_to_path(root / "ca.pem")
            cert.cert_chain_pems[0].write_to_path(root / "cert.pem")
            cert.private_key_pem.write_to_path(root / "key.pem")
            Handler.certfile = str(root / "cert.pem")
            Handler.keyfile = str(root / "key.pem")
            Handler.tls_control_required = Handler.tls_data_required = True
            if self.tls_mode == "implicit":
                class ImplicitHandler(Handler):
                    def handle(self):
                        self.secure_connection(self.ssl_context)

                    def handle_ssl_established(self):
                        super().handle()

                Handler = ImplicitHandler

        Handler.authorizer.add_user("dev", "test", str(self.remote), perm="elradfmwMT")
        Handler.authorizer.add_anonymous(str(self.remote))
        self.handler = Handler
        self.changes = Handler.changes
        loop = IOLoop()
        server = FTPServer(("127.0.0.1", 0), Handler, ioloop=loop)
        self.session = Session(protocol="FTPS" if self.tls_mode else "FTP",
                               tls_mode=self.tls_mode or "explicit",
                               ca_file=str(root / "ca.pem") if self.tls_mode else "",
                               name="FTP test", user="dev", password="test",
                               host="127.0.0.1", port=server.socket.getsockname()[1],
                               local=str(self.local))
        running = threading.Event()

        def serve():
            while not running.is_set():
                loop.poll(0.02)
                loop.sched.poll()
            server.close_all()

        thread = threading.Thread(target=serve, daemon=True)
        thread.start()
        self.addCleanup(thread.join, 2)
        self.addCleanup(running.set)
        self.window = MainWindow(self.store)
        self.window.show()
        self.addCleanup(self.shutdown)

    def open_page(self, *, proxy="direct"):
        page = self.window.open_session(replace(self.session, proxy=proxy))
        self.wait(lambda: not page.busy)
        return page

    def shutdown(self):
        self.window.close()
        self.wait(lambda: not self.window.retiring)
        self.info.assert_not_called()

    def wait(self, ready):
        deadline = time.monotonic() + 8
        while not ready():
            self.app.processEvents()
            time.sleep(.005)
            self.assertLess(time.monotonic(), deadline)
        self.app.processEvents()
        if self.warning.called:
            self.fail(str(self.warning.call_args))


class FTPTests(StageFour, FTPFixture):
    def test_manager_proxy_inheritance_and_override(self):
        with local_proxy("HTTP") as (prefs, global_ports), local_proxy("SOCKS4") as (custom, custom_ports):
            dialog = SessionManager(self.store, self.window, settings=prefs)
            dialog.show()
            form = dialog.editor
            form.load(self.session)
            with patch.object(QMessageBox, "information") as info:
                for mode in ("", "direct", "SOCKS4"):
                    form.use_global_proxy.setChecked(mode == "")
                    if mode:
                        form.proxy.setCurrentIndex(form.proxy.findData(mode))
                    if mode == "SOCKS4":
                        form.fields["proxy_host"].setText(custom.proxy_host)
                        form.proxy_port.setValue(custom.proxy_port)
                        form.fields["proxy_user"].setText(custom.proxy_user)
                    form.test.click()
                    self.wait(lambda: dialog.probe is None)
            self.assertEqual(info.call_count, 3)
            self.assertEqual(global_ports, [self.session.port])
            self.assertEqual(custom_ports, [self.session.port])
            dialog.close()

    def test_chmod_unavailable(self):
        self.handler.proto_cmds = self.handler.proto_cmds.copy()
        del self.handler.proto_cmds["SITE CHMOD"]
        (self.remote / "test").write_bytes(b"test")
        client = FTPClient(self.session)
        self.addCleanup(client.close)
        with self.assertRaisesRegex(NotImplementedError, "SITE CHMOD"):
            client.run(lambda channel: channel.chmod("/test", 0o644))
        self.assertFalse(self.changes)

    def test_form_probe_and_persistence(self):
        dialog = SessionManager(self.store, self.window)
        dialog.show()
        form = dialog.editor
        form.fields["password"].setText("ssh-only")
        form.protocol.setCurrentText("FTP")
        self.assertEqual(form.port.value(), 21)
        self.assertFalse(form.fields["password"].text())
        self.assertTrue(form.config.isHidden())
        self.assertTrue(form.auth.isHidden())
        self.assertTrue(form.ftp_warning.isVisible())
        form.load(self.session)
        with patch.object(QMessageBox, "information") as info:
            form.test.click()
            self.wait(lambda: dialog.probe is None)
            self.assertEqual(info.call_args.args[1], "FTP")
        dialog.save()
        row = Store(self.store.path).sessions[dialog.sid]
        self.assertEqual((row.protocol, row.port, row.password), ("FTP", self.session.port, ""))
        form.port.setValue(21)
        form.protocol.setCurrentText("SFTP")
        self.assertEqual(form.port.value(), 22)
        self.assertFalse(form.config.isHidden())
        dialog.close()

    def test_no_downgrade(self):
        self.session.protocol = "FTPS"
        with self.assertRaises(ftplib.error_perm):
            FTPClient(self.session).run(lambda channel: channel.normalize("/"))
        self.assertNotIn("USER", self.handler.commands)
        self.assertNotIn("PASS", self.handler.commands)

    def test_commands_and_editor(self):
        name = "сайт 1"
        folder = self.local / name
        folder.mkdir()
        data = os.urandom(320000)
        (folder / "test.bin").write_bytes(data)
        (folder / "index.php").write_bytes(b"first")
        page = self.window.open_session(self.session)
        self.wait(lambda: not page.busy)

        def command(pane, key, filename=None):
            tree = pane.tree
            tree.setFocus()
            if filename:
                tree.setCurrentItem(tree.findItems(filename, Qt.MatchExactly)[0])
            QTest.keyClick(tree, key)
            self.wait(lambda: not page.busy)

        command(page.left, Qt.Key_F5, name)
        self.assertEqual((self.remote / name / "test.bin").read_bytes(), data)
        command(page.right, Qt.Key_Return, name)
        with patch("core.file_watcher.launch_editor") as launch:
            command(page.right, Qt.Key_F4, "index.php")
            self.wait(lambda: launch.called)
            local = launch.call_args.args[0]
        self.assertEqual(local.read_bytes(), b"first")
        replacement = local.with_suffix(".tmp")
        replacement.write_bytes(b"updated")
        replacement.replace(local)
        self.wait(lambda: self.window.notice.isActive())
        self.assertEqual((self.remote / name / "index.php").read_bytes(), b"updated")
        command(page.right, Qt.Key_Backspace)
        with patch.object(QInputDialog, "getText", return_value=("new", True)):
            command(page.right, Qt.Key_F7)
        self.assertTrue((self.remote / "new").is_dir())
        with patch.object(QInputDialog, "getText", return_value=("copy", True)):
            command(page.right, Qt.Key_F6, name)
        command(page.right, Qt.Key_F5, "copy")
        self.assertEqual((self.local / "copy/test.bin").read_bytes(), data)
        command(page.right, Qt.Key_F8, "copy")
        self.assertFalse((self.remote / "copy").exists())

    def test_reconnect_and_conflict(self):
        client = FTPClient(self.session)
        self.addCleanup(client.close)
        (self.remote / "test").write_bytes(b"original")
        (self.local / "test").write_bytes(b"new")
        client.run(lambda channel: channel.ftp.quit())
        self.assertIn("test", client.run(lambda channel: channel.listdir("/")))
        with self.assertRaises(FileExistsError):
            copy_batch(client, False, str(self.local), "/", ["test"], lambda *args: None)
        self.assertEqual((self.remote / "test").read_bytes(), b"original")

    def test_legacy_and_import(self):
        self.handler.proto_cmds = self.handler.proto_cmds.copy()
        del self.handler.proto_cmds["MLSD"]
        (self.remote / "one two.txt").write_bytes(b"text")
        self.session.user = self.session.password = ""
        client = FTPClient(self.session)
        self.addCleanup(client.close)
        self.assertEqual(client.run(lambda channel: channel.listdir("/")), ["one two.txt"])
        self.assertEqual(parse_list("01-20-24  02:05PM  <DIR>  foo bar").filename, "foo bar")
        ini = self.local / "WinSCP.ini"
        ini.write_text(r"""[Sessions\ftp]
HostName=test
FSProtocol=5
[Sessions\secure]
HostName=secure
FSProtocol=5
Ftps=1
[Sessions\explicit]
HostName=secure2
FSProtocol=5
Ftps=3
[Sessions\custom]
HostName=secure3
FSProtocol=5
Ftps=2
PortNumber=2221
[Sessions\unknown]
HostName=unknown
FSProtocol=5
Ftps=99
""")
        skipped = []
        imported, implicit, explicit, custom = read_ini(ini, skipped_ftps=skipped)
        self.assertEqual(skipped, ["unknown"])
        self.assertEqual((imported.protocol, imported.port), ("FTP", 21))
        self.assertEqual((implicit.protocol, implicit.tls_mode, implicit.port), ("FTPS", "implicit", 990))
        self.assertEqual((explicit.protocol, explicit.tls_mode, explicit.port), ("FTPS", "explicit", 21))
        self.assertEqual((custom.protocol, custom.tls_mode, custom.port), ("FTPS", "explicit", 2221))


class ExplicitTests(StageFour, FTPFixture):
    tls_mode = "explicit"

    def test_require_protected_data(self):
        def refuse(handler, arg):
            handler.respond("534 PROT P unavailable")

        with patch.object(self.handler, "ftp_PROT", refuse):
            with self.assertRaises(ftplib.error_perm):
                FTPClient(self.session).run(lambda channel: channel.listdir("/"))
        self.assertNotIn("MLSD", self.handler.commands)
        self.assertNotIn("LIST", self.handler.commands)

    def test_commands_and_editor(self):
        FTPTests.test_commands_and_editor(self)
        commands = self.handler.commands
        self.assertEqual("AUTH" in commands, self.tls_mode == "explicit")
        for cmd in ("PBSZ", "PROT", "MLSD", "RETR", "STOR"):
            self.assertIn(cmd, commands)

    def test_verify_certificate(self):
        self.session.ca_file = ""
        with self.assertRaises(ssl.SSLCertVerificationError):
            FTPClient(self.session).run(lambda channel: channel.normalize("/"))
        self.assertNotIn("USER", self.handler.commands)

    def test_verify_name(self):
        self.session.host = "localhost"
        with self.assertRaises(ssl.SSLCertVerificationError) as error:
            FTPClient(self.session).run(lambda channel: channel.normalize("/"))
        self.assertIn("mismatch", error.exception.verify_message.lower())
        self.assertNotIn("USER", self.handler.commands)

    def test_probe_and_form(self):
        dialog = SessionManager(self.store, self.window)
        dialog.show()
        form = dialog.editor
        form.protocol.setCurrentText("FTPS")
        self.assertTrue(form.tls_mode.isVisible())
        self.assertFalse(form.ftp_warning.isVisible())
        self.assertEqual(form.port.value(), 21)
        form.tls_mode.setCurrentIndex(form.tls_mode.findData("implicit"))
        self.assertEqual(form.port.value(), 990)
        form.port.setValue(2210)
        form.tls_mode.setCurrentIndex(0)
        self.assertEqual(form.port.value(), 2210)
        form.load(self.session)
        with patch.object(QMessageBox, "information") as info:
            form.test.click()
            self.wait(lambda: dialog.probe is None)
            self.assertEqual(info.call_args.args[1], "FTPS")
        dialog.save()
        saved = Store(self.store.path).sessions[dialog.sid]
        self.assertEqual((saved.protocol, saved.tls_mode, saved.port, saved.ca_file),
                         ("FTPS", self.tls_mode, self.session.port, self.session.ca_file))
        dialog.close()


class ImplicitTests(ExplicitTests):
    tls_mode = "implicit"

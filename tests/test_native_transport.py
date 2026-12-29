"""Real loopback protocol tests. TWINSCP_TEST_NATIVE selects the Rust executable."""
import os
import sys
import threading
import unittest
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from dataclasses import replace
from pathlib import Path
from queue import Queue
from time import sleep
from unittest.mock import patch

from cryptography.hazmat.primitives import serialization
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
import paramiko

from tests import test_commander
from tests.test_ftp import FTPFixture
from tests.proxy_server import local_proxy

from core.native_transport import NativeTransport, probe_tunnel
from core.session_store import Session
from core.settings import Settings
from core.sftp_client import UnknownHost


def client(session, settings=Settings()):
    exe = str(Path(os.environ["TWINSCP_TEST_NATIVE"]).resolve())
    return closing(NativeTransport(replace(session, timeout=session.timeout or 5), settings, exe))


requires_rust = unittest.skipUnless(os.environ.get("TWINSCP_TEST_NATIVE"), "Rust executable not requested")


@requires_rust
class NativeFTP(FTPFixture):
    def test_worker_exit_does_not_repeat_a_write(self):
        with client(self.session) as transport:
            transport.request("mutate", key=7, remote=True, path="/", names=[], value="created")
            worker = transport.worker
            worker.process.stdin.close()
            worker.reader.join(timeout=5)
            self.assertTrue(worker.stopped)
            self.assertEqual(transport.listing(True, "/", "")[1][0].name, "created")
            self.assertIsNot(transport.worker, worker)
            self.assertEqual(self.handler.commands.count("MKD"), 1)

    def test_bad_proxy_never_retries_direct(self):
        executable = str(Path(os.environ["TWINSCP_TEST_NATIVE"]).resolve())
        with local_proxy("HTTP") as (prefs, ports):
            elapsed = probe_tunnel(executable, prefs, self.session.host, self.session.port)
            self.assertGreaterEqual(elapsed, 0)
            self.assertEqual(ports, [self.session.port])
            with client(replace(self.session, proxy=""), replace(prefs, proxy_password="wrong")) as transport:
                with self.assertRaisesRegex(OSError, "407"):
                    transport.request("probe")
            self.assertNotIn("USER", self.handler.commands)

    def test_legacy_list_and_no_overwrite(self):
        self.handler.proto_cmds = self.handler.proto_cmds.copy()
        del self.handler.proto_cmds["MLSD"]
        (self.remote / "old file").write_bytes(b"old")
        (self.local / "old file").write_bytes(b"new")
        with client(self.session) as transport:
            path, files = transport.listing(True, "/", "/missing")
            self.assertEqual((path, files[0].name), ("/", "old file"))
            with self.assertRaises(OSError):
                transport.request("copy", remote=False, src=str(self.local), dst="/", names=["old file"])
            self.assertEqual((self.remote / "old file").read_bytes(), b"old")
        self.assertIn("LIST", self.handler.commands)

    def test_local_mutations_do_not_connect(self):
        folder = str(self.local)
        with client(self.session) as transport:
            def action(key, names, value=""):
                transport.request("mutate", key=key, remote=False, path=folder, names=names, value=value)

            action(7, [], "директория")
            action(6, ["директория"], "new")
            (self.local / "new" / "data").write_bytes(b"data")
            with self.assertRaises(OSError):
                action(8, [".."])
            self.assertEqual(transport.listing(False, folder, "")[1][0].name, "new")
            action(8, ["new"])
            self.assertFalse((self.local / "new").exists())
            self.assertFalse(self.handler.commands)


@requires_rust
class NativeTLS(FTPFixture):
    tls_mode = "explicit"

    def test_no_cleartext_after_tls_error(self):
        for config in (replace(self.session, ca_file=""), replace(self.session, host="localhost")):
            with client(config) as transport, self.assertRaises(OSError):
                transport.request("probe")
        self.assertNotIn("USER", self.handler.commands)
        self.assertNotIn("PASS", self.handler.commands)
        if self.tls_mode == "explicit":
            self.assertIn("AUTH", self.handler.commands)

    def test_refused_protection(self):
        def refuse(handler, arg):
            handler.respond("534 PROT P unavailable")

        with patch.object(self.handler, "ftp_PROT", refuse), client(self.session) as transport:
            with self.assertRaisesRegex(OSError, "534"):
                transport.listing(True, "/", "")
        self.assertNotIn("MLSD", self.handler.commands)
        self.assertNotIn("LIST", self.handler.commands)

    def test_ftp_authentication_needs_tls(self):
        # A refused AUTH or a missing initial handshake must abort before USER.
        if self.tls_mode == "explicit":
            def refuse(handler, arg):
                handler.respond("534 TLS unavailable")

            with patch.object(self.handler, "ftp_AUTH", refuse), client(self.session) as transport:
                with self.assertRaisesRegex(OSError, "534"):
                    transport.request("probe")
        else:
            with client(replace(self.session, tls_mode="explicit", timeout=1)) as transport, self.assertRaises(OSError):
                transport.request("probe")
        self.assertNotIn("USER", self.handler.commands)

    def test_proxy_for_control_and_data(self):
        for kind in ("HTTP", "SOCKS4", "SOCKS5"):
            with self.subTest(kind=kind), local_proxy(kind) as (prefs, ports), \
                    client(replace(self.session, proxy=""), prefs) as transport:
                self.assertEqual(transport.listing(True, "/", ""), ("/", []))
                self.assertEqual(ports[0], self.session.port)
                self.assertNotEqual(ports[1], self.session.port)
        self.assertIn("PBSZ", self.handler.commands)
        self.assertIn("PROT", self.handler.commands)
        self.assertEqual("AUTH" in self.handler.commands, self.tls_mode == "explicit")


class NativeImplicit(NativeTLS):
    tls_mode = "implicit"


@requires_rust
class NativeSSH(unittest.TestCase):
    def setUp(self):
        self.server = test_commander.Commander()
        self.server.setUp()
        self.addCleanup(self.server.doCleanups)
        self.server.window.hide()
        self.hosts = self.server.local.parent / "known_hosts"
        self.enterContext(patch("core.sftp_client.HOSTS", self.hosts))
        self.session = Session(host="127.0.0.1", user="dev", password="test", port=self.server.port,
                               use_config=False, remember_host=True, local=str(self.server.local))

    def test_save_during_upload_uses_a_stable_snapshot(self):
        target = self.server.remote / "edit.txt"
        target.write_bytes(b"old")
        script = self.server.local / "editor.py"
        marker = self.server.local / "opened"
        script.write_text(
            "from pathlib import Path\nimport sys\n"
            "Path(sys.argv[1]).write_text(sys.argv[2], encoding='utf8')\n"
            "Path(sys.argv[2]).write_bytes(b'first')\n", encoding="utf8")
        options = dict(editor=f'"{sys.executable}" "{script}" "{marker}"', auto_upload=True,
                       retention_days=0)
        events = Queue()
        started = threading.Event()
        resume = threading.Event()
        original = test_commander.Sandbox.open

        def delayed(server, path, flags, attr):
            if flags & os.O_WRONLY:
                started.set()
                resume.wait(6)
            return original(server, path, flags, attr)

        with client(self.session) as transport, patch.object(test_commander.Sandbox, "open", delayed):
            transport.notify = events.put
            with self.assertRaises(UnknownHost) as first:
                transport.request("probe")
            transport.trust(first.exception)
            transport.request("probe")
            transport.request("editor", action=dict(kind="open", path="/edit.txt", remote=True,
                                                     settings=options))
            try:
                self.assertTrue(started.wait(6))
                local = Path(marker.read_text(encoding="utf8"))
                for i in range(10):
                    tmp = local.with_suffix(".tmp")
                    tmp.write_bytes(str(i).encode())
                    tmp.replace(local)
                self.assertEqual(transport.listing(True, "/two", "")[0], "/two")
            finally:
                resume.set()
            for length in (5, 1):
                event = events.get(timeout=6)
                self.assertEqual(event["event"], "uploaded", event)
                self.assertEqual(event["attrs"]["size"], length)
            self.assertEqual(target.read_bytes(), b"9")
        self.assertFalse(local.exists())

    def test_trust_and_reject_mismatch(self):
        with client(replace(self.session, strict=True)) as transport, self.assertRaises(OSError):
            transport.request("probe")
        with client(self.session) as transport:
            with self.assertRaises(UnknownHost) as first:
                transport.request("probe")
            transport.trust(first.exception)
            self.assertEqual(transport.request("probe"), "/")
        self.assertNotIn(self.session.host, self.hosts.read_text("ascii"))
        with client(replace(self.session, strict=True)) as transport:
            self.assertEqual(transport.request("probe"), "/")
        other = paramiko.RSAKey.generate(2048)
        self.hosts.write_text(f"[127.0.0.1]:{self.server.port} ssh-rsa {other.get_base64()}\n", "ascii")
        with client(self.session) as transport, self.assertRaisesRegex(OSError, "изменился"):
            transport.request("probe")

    def test_encrypted_user_key_and_config_alias(self):
        home = self.hosts.parent
        ssh = home / ".ssh"
        ssh.mkdir()
        (ssh / "config").write_text(
            f"Host alias\n    HostName 127.0.0.1\n    User dev\n    Port {self.server.port}\n", "ascii")
        key = Ed25519PrivateKey.generate()
        path = home / "ключ"
        path.write_bytes(key.private_bytes(serialization.Encoding.PEM, serialization.PrivateFormat.OpenSSH,
                                           serialization.BestAvailableEncryption(b"temporary")))
        public = key.public_key().public_bytes(serialization.Encoding.OpenSSH, serialization.PublicFormat.OpenSSH)

        def verify(server, user, received):
            if user == "dev" and public.split()[1].decode() == received.get_base64():
                return paramiko.AUTH_SUCCESSFUL
            return paramiko.AUTH_FAILED

        session = Session(host="alias", auth="key", key=str(path), passphrase="temporary")
        with patch.object(Path, "home", return_value=home), \
                patch.object(test_commander.Login, "check_auth_publickey", verify), client(session) as transport:
            with self.assertRaises(UnknownHost) as first:
                transport.request("probe")
            transport.trust(first.exception)
            self.assertEqual(transport.request("probe"), "/")

    def test_reconnect_after_server_disconnect(self):
        with client(self.session) as transport:
            with self.assertRaises(UnknownHost) as first:
                transport.request("probe")
            transport.trust(first.exception)
            self.assertEqual(transport.request("probe"), "/")
            self.server.transports[-1].close()
            # Allow the SSH reader to observe the TCP shutdown.
            sleep(0.15)
            self.assertEqual(transport.listing(True, "/two", "")[0], "/two")
            self.assertEqual(len(self.server.transports), 3)

    def test_channel_limit_and_background_listing(self):
        self.server.server_limit = 2
        names = [f"файл {i}" for i in range(9)]
        for name in names:
            (self.server.local / name).write_bytes(os.urandom(96 * 1024))
        with local_proxy("SOCKS5") as (prefs, ports), \
                client(replace(self.session, proxy=""), prefs) as transport:
            with self.assertRaises(UnknownHost) as first:
                transport.request("probe")
            transport.trust(first.exception)
            transport.request("probe")
            with ThreadPoolExecutor(2) as pool:
                copy = pool.submit(transport.request, "copy", remote=False, names=names,
                                   src=str(self.server.local), dst="/")
                self.assertEqual(transport.listing(True, "/two", "")[0], "/two")
                copy.result(timeout=20)
            for name in names:
                self.assertEqual((self.server.local / name).read_bytes(), (self.server.remote / name).read_bytes())
            self.assertEqual(ports, [self.server.port, self.server.port])

import shlex
import unittest
from io import BytesIO
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import Mock

from core.client import create_client
from core.scp_client import SCPClient, SCPChannel, _Reader, _command
from core.session_store import read_ini
from core.settings import ConnectionDefaults


class SCPTests(unittest.TestCase):
    def test_defaults_and_import(self):
        session = ConnectionDefaults(protocol="SCP", auth="key", key="test.key").session()
        self.assertEqual((session.port, session.auth, session.key), (22, "key", "test.key"))
        self.assertIsInstance(create_client(session), SCPClient)
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "WinSCP.ini"
            path.write_text("[Sessions\\Example]\nFSProtocol=0\nHostName=localhost\n"
                            "PublicKeyFile=test.key\nPortNumber=2222\n")
            imported, = read_ini(path)
            self.assertEqual((imported.protocol, imported.port, imported.key),
                             ("SCP", 2222, "test.key"))

    def test_paths_are_single_arguments(self):
        path = "/home/tester/файл ' $x ; (1).txt"
        self.assertEqual(shlex.split(_command("scp", "-f", "--", path)),
                         ["LC_ALL=C", "scp", "-f", "--", path])
        for bad in ("a\nb", "a\rb", "a\0b"):
            with self.assertRaises(ValueError):
                SCPChannel._check_path(bad)

    def test_failed_or_truncated_download(self):
        for data in (b"ab", b"abc", b"abc\1read error\n", b"abc\0extra"):
            reader = _Reader(Mock(), BytesIO(data), 3)
            with self.subTest(data=data), self.assertRaises(OSError):
                while reader.read(1024):
                    pass

    def test_empty_file_requires_ack(self):
        channel = Mock()
        channel.recv_exit_status.return_value = 0
        reader = _Reader(channel, BytesIO(b"\0"), 0)
        self.assertEqual(reader.read(4096), b"")
        channel.sendall.assert_called_once_with(b"\0")

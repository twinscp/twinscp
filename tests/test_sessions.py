import tempfile
import unittest
from pathlib import Path

from core.session_store import Store, read_ini


class Sessions(unittest.TestCase):
    def test_legacy_channel_limit(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sessions.json"
            path.write_text('{"sessions":[{"id":"old"}]}', encoding="utf-8")
            self.assertEqual(Store(path).sessions["old"].max_channels, 5)

    def test_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            ini = Path(tmp) / "WinSCP.ini"
            ini.write_text(r"""[Sessions\Default%20Settings]
HostName=ignored
[Sessions\Work%2FWeb\My%20Site]
HostName=example.org
PortNumber=2222
UserName=dev
LocalDirectory=C:\Projects\site
RemoteDirectory=/var/www
PublicKeyFile=C:\Projects\keys\id
""", encoding="utf-8")
            s, = read_ini(ini, "c:\\projects\\", "/home/dev/")
            self.assertEqual(s.max_channels, 5)
            self.assertEqual((s.folder, s.name, s.port, s.user, s.remote),
                             ("Work/Web", "My Site", 2222, "dev", "/var/www"))
            self.assertEqual(Path(s.local), Path("/home/dev/site"))
            self.assertEqual(Path(s.key), Path("/home/dev/keys/id"))
            s.password = s.passphrase = "SECRET"
            store = Store(Path(tmp) / "sessions.json")
            store.unique(s)
            store.save()
            self.assertNotIn("SECRET", store.path.read_text("utf-8"))
            store = Store(store.path)
            self.assertEqual(store.folders, {"Work", "Work/Web"})
            store.change_folder("Work", "New")
            self.assertEqual(store.sessions[s.id].folder, "New/Web")
            store.change_folder("New")
            self.assertFalse(store.sessions)

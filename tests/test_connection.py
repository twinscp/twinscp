import unittest
from unittest.mock import patch

from core.session_store import Session
from core.sftp_client import SFTPClient
from core.proxy import PROXIES


class Connection(unittest.TestCase):
    @patch("core.sftp_client.paramiko.SSHClient")
    @patch("core.proxy.socks.create_connection")
    def test_auth_and_proxy(self, create, ssh):
        for mode in ("agent", "key", "password"):
            with self.subTest(mode=mode), patch("core.sftp_client.Path.exists", return_value=False):
                session = Session(auth=mode, host="example.org", user="dev",
                                  password="test", key="id_ed25519", passphrase="phrase",
                                  keepalive=45, proxy="SOCKS5", proxy_host="proxy.example.org")
                client = SFTPClient(session)
                client.run(lambda channel: None)
                create.assert_called_with(
                    ("example.org", 22), timeout=12, proxy_type=PROXIES["SOCKS5"],
                    proxy_addr="proxy.example.org", proxy_port=1080,
                    proxy_username=None, proxy_password=None)
                args = ssh.return_value.connect.call_args.kwargs
                self.assertIs(args["sock"], create.return_value)
                self.assertEqual(args["allow_agent"], mode == "agent")
                self.assertEqual(args["look_for_keys"], mode == "agent")
                self.assertEqual(args["password"], "test" if mode == "password" else None)
                self.assertEqual(args["key_filename"], ["id_ed25519"] if mode == "key" else None)
                self.assertEqual(args["passphrase"], "phrase" if mode == "key" else None)
                ssh.return_value.get_transport.return_value.set_keepalive.assert_called_with(45)
                client.close()

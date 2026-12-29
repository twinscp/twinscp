"""Roundtrip against the project's isolated Docker Compose services."""
import os
import subprocess
import sys
from queue import Empty, Queue
from contextlib import closing
from pathlib import Path
from tempfile import TemporaryDirectory
from unittest.mock import patch
from uuid import uuid4

from core.native_transport import NativeTransport
from core.session_store import Session
from core.settings import Settings
from tests.docker_smoke import LOGIN, DATA


def roundtrip(client, root):
    events = Queue()
    client.notify = events.put
    home = client.request("probe").rstrip("/") or "/"
    name = "Тест ' $x ; " + uuid4().hex
    source = root / "source"
    source.mkdir()
    folder = source / name
    folder.mkdir()
    download = root / "download"
    download.mkdir()
    payload = DATA * 4
    (folder / "test.bin").write_bytes(payload)
    (folder / "empty").touch()
    (folder / "правка.txt").write_bytes(b"before")
    (folder / "nested").mkdir()
    (folder / "nested" / "data.bin").write_bytes(DATA)
    progress = []
    remote = home.rstrip("/") + "/" + name

    def mutate(key, names, value=""):
        client.request("mutate", key=key, remote=True, path=remote, names=names, value=value)

    def upload():
        client.request("copy", src=str(source), dst=home, names=[name], remote=False,
                       progress=lambda *args: progress.append(args))

    try:
        upload()
        assert progress
        path, rows = client.listing(True, remote, "")
        assert path == remote
        assert {e.name for e in rows} == {"test.bin", "empty", "правка.txt", "nested"}
        try:
            upload()
        except OSError:
            pass
        else:
            raise AssertionError("an existing directory was overwritten")
        mutate(7, [], "new")
        mutate(6, ["empty"], "renamed")
        mutate(6, ["test.bin", "renamed"], "new")
        path = remote + "/правка.txt"
        mode = client.request("permissions", path=path)
        assert mode is not None
        assert client.request("permissions", path=path, mode=0o640) == 0o640
        assert client.request("permissions", path=path) == 0o640
        preview = client.request("preview", path=path, remote=True)
        snapshot = Path(preview["local"])
        assert snapshot.read_bytes() == b"before"
        client.request("release", token=preview["token"])
        assert not snapshot.exists()

        editor = root / "test editor.py"
        editor.write_text(
            "from pathlib import Path\nimport sys\n"
            "sys.stderr = Path(__file__).with_suffix('.log').open('w', encoding='utf8')\n"
            "p = Path(sys.argv[1])\n"
            "p.with_suffix('.tmp').write_bytes(b'updated')\n"
            "p.with_suffix('.tmp').replace(p)\n"
            "Path(__file__).with_suffix('.saved').touch()\n", encoding="utf8")
        options = dict(editor=f'"{sys.executable}" "{editor}" "{{file}}"',
                       auto_upload=True, retention_days=0)
        client.request("editor", action=dict(kind="open", path=path, remote=True, settings=options))
        try:
            result = events.get(timeout=15)
        except Empty as exc:
            saved = editor.with_suffix(".saved").exists()
            log = editor.with_suffix(".log")
            reason = log.read_text(encoding="utf8") if log.exists() else "test editor did not start"
            raise AssertionError(f"Upload timed out (test editor saved = {saved}) {reason}") from exc
        assert result["event"] == "uploaded" and result["attrs"]["size"] == 7, result
        client.request("copy", src=home, dst=str(download), names=[name], remote=True)
        result = download / name
        assert (result / "new" / "test.bin").read_bytes() == payload
        assert (result / "new" / "renamed").read_bytes() == b""
        assert (result / "nested" / "data.bin").read_bytes() == DATA
        assert (result / "правка.txt").read_bytes() == b"updated"
    finally:
        if name in [e.name for e in client.listing(True, home, "")[1]]:
            client.request("mutate", key=8, names=[name], remote=True, path=home, value="")
    assert name not in [e.name for e in client.listing(True, home, "")[1]]


def main():
    executable = str(Path(os.environ["TWINSCP_TEST_NATIVE"]).resolve())
    with TemporaryDirectory() as tmp:
        root = Path(tmp)
        ca = root / "server.pem"
        ca.write_bytes(subprocess.check_output(
            ["docker", "compose", "exec", "-T", "ftp", "cat", "/tls/server.pem"]))
        public = subprocess.check_output(
            ["docker", "compose", "exec", "-T", "ssh", "cat", "/keys/host.pub"])
        hosts = root / "known_hosts"
        hosts.write_bytes(b"[127.0.0.1]:2222 " + public)
        with patch("core.sftp_client.HOSTS", hosts):
            for protocol, port, tls in [
                ("SFTP", 2222, "explicit"), ("SCP", 2222, "explicit"),
                ("FTP", 2121, "explicit"), ("FTPS", 2121, "explicit"), ("FTPS", 2990, "implicit")
            ]:
                session = Session(**LOGIN, protocol=protocol, port=port, tls_mode=tls,
                                  ca_file=str(ca), strict=True, use_config=False, timeout=10)
                with closing(NativeTransport(session, Settings(), executable)) as client, \
                        TemporaryDirectory(dir=tmp) as local:
                    roundtrip(client, Path(local))
                print(protocol, port, "OK", flush=True)


if __name__ == "__main__":
    main()

"""Client for one Rust transfer process per tab. No Qt or socket I/O here."""
import base64
import getpass
import json
import os
import subprocess
import sys
from concurrent.futures import ThreadPoolExecutor
from contextlib import closing
from pathlib import Path
from queue import SimpleQueue
from threading import Lock, Thread
from types import SimpleNamespace

import paramiko

from core import sftp_client
from core.session_store import Session
from core.sftp_client import Entry, UnknownHost


def _environment():
    # Keep the MinGW Qt client independent from PySide's Windows DLLs.
    env = os.environ.copy()
    if sys.platform == "win32" and "PySide6" in sys.modules:
        pyside = os.path.normcase(os.path.dirname(sys.modules["PySide6"].__file__))
        env["PATH"] = os.pathsep.join(p for p in env["PATH"].split(os.pathsep)
                                      if os.path.normcase(p) != pyside)
    return env


def _frame(data):
    return json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode() + b"\n"


class _Worker:
    """Multiplex replies without serializing navigation behind an active copy."""

    def __init__(self, executable, config, notify):
        self.notify = notify
        self.lock = Lock()
        self.write_lock = Lock()
        self.pending = {}
        self.serial = 0
        self.stopped = False
        frame = _frame(config)
        self.process = subprocess.Popen(
            [executable, "--transport"], env=_environment(),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            creationflags=getattr(subprocess, "CREATE_NO_WINDOW", 0))
        self.reader = Thread(target=self._receive, daemon=True, name="twinscp-rust")
        self.reader.start()
        try:
            self.process.stdin.write(frame)
            self.process.stdin.flush()
        except OSError:
            self.close()
            raise

    def _receive(self):
        try:
            for line in self.process.stdout:
                reply = json.loads(line)
                if "event" in reply:
                    if self.notify:
                        self.notify(reply)
                    continue
                with self.lock:
                    queue = self.pending.get(reply["id"])
                if queue is not None:
                    queue.put(reply)
        except (OSError, ValueError, TypeError, KeyError):
            pass
        finally:
            with self.lock:
                self.stopped = True
                for queue in self.pending.values():
                    queue.put({"error": "Потеряно соединение с файловым процессом Rust."})

    def call(self, op, progress, **data):
        queue = SimpleQueue()
        with self.lock:
            if self.stopped:
                raise OSError("Файловый процесс Rust завершился.")
            self.serial += 1
            index = self.serial
            self.pending[index] = queue
        try:
            with self.write_lock:
                self.process.stdin.write(_frame(dict(id=index, op=op, **data)))
                self.process.stdin.flush()
            while True:
                reply = queue.get()
                if "progress" not in reply:
                    return reply
                if progress:
                    progress(*reply["progress"])
        finally:
            with self.lock:
                self.pending.pop(index, None)

    def close(self):
        try:
            self.process.stdin.close()
        except BrokenPipeError:
            pass
        self.process.wait()
        self.reader.join()
        self.process.stdout.close()


class NativeTransport:
    def __init__(self, session, settings, executable):
        self.notify = None
        self.controls = ThreadPoolExecutor(max_workers=1, thread_name_prefix="twinscp-control")
        self.session = settings.resolve_proxy(session)
        self.executable = executable
        self.lock = Lock()
        self.worker = None
        self.pinned = None
        self.host = None

    def _config(self):
        s = self.session
        data = {field: getattr(s, field) for field in (
            "protocol", "host", "port", "user", "auth", "strict", "timeout", "keepalive",
            "max_channels", "tls_mode", "proxy", "proxy_host", "proxy_port", "proxy_user")}
        data.update(ca_file=os.path.expanduser(s.ca_file),
                    password=s.password if s.auth == "password" or s.protocol in ("FTP", "FTPS") else "",
                    passphrase=s.passphrase if s.auth == "key" else "",
                    proxy_password=s.proxy_password if s.proxy else "")
        if s.protocol not in ("SFTP", "SCP"):
            return data
        # Reuse the same OpenSSH aliases, hashed known_hosts and host key
        # confirmation policy as the original client. Rust verifies the key
        # at handshake time, before sending credentials.
        path = Path.home() / ".ssh" / "config"
        opts = {}
        if (s.use_config or s.auth == "agent") and path.exists():
            opts = paramiko.SSHConfig.from_path(str(path)).lookup(s.host)
        host = opts.get("hostname", s.host)
        port = int(opts.get("port", 22)) if s.port == 22 else s.port
        self.host = host if port == 22 else f"[{host}]:{port}"
        identities = []
        if s.auth == "key":
            if not s.key:
                raise ValueError("Укажите файл приватного ключа.")
            identities = [os.path.expanduser(s.key)]
        elif s.auth == "agent":
            identities = [os.path.expanduser(k) for k in opts.get("identityfile", [])]
            identities.extend(str(path.with_name(name)) for name in ("id_ed25519", "id_ecdsa", "id_rsa"))
        keys = paramiko.HostKeys()
        with sftp_client.HOSTS_LOCK:
            for source in (path.with_name("known_hosts"), sftp_client.HOSTS):
                if source.is_file():
                    keys.load(str(source))
        trusted = [key.get_base64() for key in (keys.lookup(self.host) or {}).values()]
        if self.pinned is not None:
            if self.host != self.pinned.host or (trusted and self.pinned.key.get_base64() not in trusted):
                raise OSError("Ключ или адрес SSH-сервера изменился.")
            trusted = [self.pinned.key.get_base64()]
        data.update(host=host, port=port, user=s.user or opts.get("user") or getpass.getuser(),
                    trusted=trusted, identities=identities)
        return data

    def trust(self, error):
        if self.session.strict or self.host != error.host:
            raise OSError("Не удалось подтвердить ключ SSH-сервера.")
        if self.session.remember_host:
            with sftp_client.HOSTS_LOCK:
                path = sftp_client.HOSTS
                path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                with path.open("a", encoding="ascii") as out:
                    name = paramiko.HostKeys.hash_host(error.host)
                    out.write(f"{name} {error.key.get_name()} {error.key.get_base64()}\n")
        self.pinned = error

    def request(self, op, *, progress=None, **data):
        with self.lock:
            if self.worker is not None and self.worker.stopped:
                # The failed request was already reported. Only a new user
                # operation can start another worker, never replay a write.
                self.worker.close()
                self.worker = None
            if self.worker is None:
                self.worker = _Worker(self.executable, self._config(), self.notify)
            worker = self.worker
        reply = worker.call(op, progress, **data)
        if "unknown" in reply:
            # Retry in a fresh process only after confirmation, pinned to this key.
            self._disconnect()
            kind, encoded, *_ = reply["unknown"].split()
            key = paramiko.PKey.from_type_string(kind, base64.b64decode(encoded, validate=True))
            raise UnknownHost(self.host, key)
        if "error" in reply:
            raise OSError(reply["error"])
        return reply["result"]

    def listing(self, remote, path, previous):
        folder, rows = self.request("list", remote=remote, path=path, previous=previous)
        return folder, [Entry(**row) for row in rows]

    def download(self, path, local):
        self.request("download", path=path, local=str(local))

    def upload(self, path, local):
        result = self.request("upload", path=path, local=str(local))
        return SimpleNamespace(st_size=result["size"], st_mtime=result["modified"])

    def post(self, op, **data):
        """Keep short control messages ordered, independently of navigation and F5."""
        def deliver():
            try:
                self.request(op, **data)
            except Exception as exc:
                if self.notify:
                    self.notify(dict(event="error", message=str(exc)))
        self.controls.submit(deliver)

    def close(self):
        self.controls.shutdown(wait=True)
        self._disconnect()

    def _disconnect(self):
        with self.lock:
            worker, self.worker = self.worker, None
        if worker:
            worker.close()


def probe_tunnel(executable, settings, host, port):
    session = Session(protocol="FTP", host=host, port=port, proxy="", timeout=10)
    with closing(NativeTransport(session, settings, executable)) as client:
        return client.request("proxy")

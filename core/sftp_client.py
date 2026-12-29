import ftplib
import os
import posixpath
import stat
from dataclasses import dataclass
from pathlib import Path
from threading import Condition, Lock

import paramiko
from core.proxy import connect_proxy
from core.session_store import CONFIG

HOSTS = CONFIG / "known_hosts"
HOSTS_LOCK = Lock()


class UnknownHost(Exception):
    def __init__(self, host, key):
        self.host = host
        self.key = key
        super().__init__(f"{host}\n{key.get_name()}  {key.fingerprint}")


class VerifyHost(paramiko.MissingHostKeyPolicy):
    def missing_host_key(self, client, hostname, key):
        raise UnknownHost(hostname, key)


@dataclass
class Entry:
    name: str
    mode: int
    size: int
    modified: float
    hidden: bool = False
    permissions_known: bool = True

    @property
    def directory(self):
        return stat.S_ISDIR(self.mode)


class SSHClientBase:
    """One SSH transport per tab. Only the borrowing worker may use a channel."""
    def __init__(self, session):
        self.session = session
        self._condition = Condition()
        self._idle = []
        self._busy = 0
        self._transfers = 0
        self._waiting = 0
        self._limit = session.max_channels
        self._connected = False
        self.ssh = paramiko.SSHClient()
        self.ssh.set_missing_host_key_policy(VerifyHost())

    def trust(self, error):
        self.ssh.get_host_keys().add(error.host, error.key.get_name(), error.key)
        if self.session.remember_host:
            with HOSTS_LOCK:
                HOSTS.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
                name = paramiko.HostKeys.hash_host(error.host)
                with HOSTS.open("a", encoding="ascii") as out:
                    out.write(f"{name} {error.key.get_name()} {error.key.get_base64()}\n")

    def close(self):
        with self._condition:
            self._condition.wait_for(lambda: not self._busy)
            self._disconnect()

    @staticmethod
    def _dispose(channel):
        try:
            channel.close()
        except (OSError, EOFError, paramiko.SSHException):
            pass  # The underlying transport may already be gone.

    def _disconnect(self):
        while self._idle:
            self._dispose(self._idle.pop())
        self.ssh.close()
        self._connected = False
        self._limit = self.session.max_channels

    def _connect(self):
        s = self.session
        config = Path.home() / ".ssh" / "config"
        opts = {}
        if (s.use_config or s.auth == "agent") and config.exists():
            opts = paramiko.SSHConfig.from_path(str(config)).lookup(s.host)
        host = opts.get("hostname", s.host)
        port = int(opts.get("port", 22)) if s.port == 22 else s.port
        agent = s.auth == "agent"
        keys = opts.get("identityfile", []) if agent else []
        if s.auth == "key":
            if not s.key:
                raise ValueError("Укажите файл приватного ключа.")
            keys = [s.key]
        self.ssh.load_system_host_keys()
        with HOSTS_LOCK:
            if HOSTS.exists():
                self.ssh.load_system_host_keys(str(HOSTS))
        if s.strict:
            self.ssh.set_missing_host_key_policy(paramiko.RejectPolicy())
        sock = None
        try:
            if s.proxy and s.proxy != "direct":
                sock = connect_proxy(s, host, port, s.timeout or 12)
            self.ssh.connect(
                host, port=port, sock=sock,
                username=s.user or opts.get("user"),
                password=(s.password or None) if s.auth == "password" else None,
                passphrase=(s.passphrase or None) if s.auth == "key" else None,
                allow_agent=agent, look_for_keys=agent,
                key_filename=[os.path.expanduser(k) for k in keys] or None,
                timeout=s.timeout or 12, banner_timeout=s.timeout or 15,
                auth_timeout=s.timeout or 20, channel_timeout=s.timeout or 20,
            )
            self.ssh.get_transport().set_keepalive(s.keepalive)
            self._connected = True
        except Exception:
            self._disconnect()
            if sock is not None:
                sock.close()
            raise

    @property
    def transfer_workers(self):
        # Reserve capacity for navigation and the editor, even for large batches.
        return max(1, self.session.max_channels - 2)

    def _acquire(self, transfer):
        with self._condition:
            if not transfer:
                self._waiting += 1
            try:
                while True:
                    if transfer and (self._waiting or self._transfers >= max(1, self._limit - 2)):
                        self._condition.wait()
                        continue
                    transport = self.ssh.get_transport()
                    if self._connected and (transport is None or not transport.is_active()):
                        if self._busy:
                            self._condition.wait()
                            continue
                        self._disconnect()
                    if not self._connected:
                        self._connect()
                    if self._idle:
                        channel = self._idle.pop()
                        if self._closed(channel):
                            self._dispose(channel)
                            continue
                    elif self._busy < self._limit:
                        try:
                            channel = self._open_channel()
                        except paramiko.ChannelException:
                            if not self._busy:
                                raise
                            # Some servers enforce a lower MaxSessions per SSH connection.
                            self._limit = self._busy
                            continue
                    else:
                        self._condition.wait()
                        continue
                    self._busy += 1
                    self._transfers += int(transfer)
                    return channel
            finally:
                if not transfer:
                    self._waiting -= 1
                    self._condition.notify_all()

    def run(self, operation, *, transfer=False):
        """Navigation and editor jobs take priority over new bulk transfers."""
        channel = self._acquire(transfer)
        reusable = False
        try:
            result = operation(channel)
            reusable = True
            return result
        finally:
            with self._condition:
                self._busy -= 1
                self._transfers -= int(transfer)
                if reusable and not self._closed(channel):
                    self._idle.append(channel)
                else:
                    self._dispose(channel)
                self._condition.notify_all()


class SFTPClient(SSHClientBase):
    def _open_channel(self):
        channel = self.ssh.open_sftp()
        channel.get_channel().settimeout(self.session.timeout or 30)
        return channel

    @staticmethod
    def _closed(channel):
        return channel.get_channel().closed


def validate_name(name, local=False):
    if (not name or name in (".", "..") or "/" in name or "\x00" in name
            or (local and os.name == "nt" and (
                any(c in name for c in '\\:*?"<>|') or name.endswith((" ", "."))
                or Path(name).is_reserved()))):
        raise ValueError(f"Недопустимое имя файла: {name!r}")
    return name


class Files:
    """Local or remote filesystem adapter used inside a worker."""
    def __init__(self, sftp=None):
        self.sftp = sftp
        self.path = posixpath if sftp else os.path

    def join(self, folder, name):
        return self.path.join(folder, validate_name(name, self.sftp is None))

    def listing(self, folder, *, previous=""):
        # Try the last visited directory only on startup, after authentication.
        if previous and previous != folder:
            try:
                return self.listing(previous)
            except (ConnectionError, TimeoutError):
                raise
            except ftplib.error_perm as exc:
                if not str(exc).startswith("550"):
                    raise
            except OSError:
                # SSH servers can return a generic I/O error for a missing directory.
                pass
        if self.sftp:
            if folder == "~" or folder.startswith("~/"):
                folder = folder[2:]
            folder = self.sftp.normalize(folder or ".")
            entries = [Entry(a.filename, a.st_mode or 0, a.st_size or 0, a.st_mtime or 0,
                             permissions_known=getattr(a, "permissions_known", a.st_mode is not None))
                       for a in self.sftp.listdir_attr(folder)]
        else:
            folder = os.path.abspath(os.path.expanduser(folder or "~"))
            entries = []
            with os.scandir(folder) as children:
                for child in children:
                    try:
                        a = child.stat(follow_symlinks=False)
                    except FileNotFoundError:
                        continue
                    hidden = bool(getattr(a, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_HIDDEN)
                    entries.append(Entry(child.name, a.st_mode, a.st_size, a.st_mtime, hidden))
        return folder, entries

    def mkdir(self, path):
        (self.sftp.mkdir if self.sftp else os.mkdir)(path)

    def stat(self, path):
        return (self.sftp.lstat if self.sftp else os.lstat)(path)

    def check_free(self, path):
        try:
            self.stat(path)
        except FileNotFoundError:
            return
        raise FileExistsError(f"Уже существует: {path}")

    def rename(self, old, new):
        self.check_free(new)
        (self.sftp.rename if self.sftp else os.rename)(old, new)

    def children(self, path):
        return self.sftp.listdir(path) if self.sftp else os.listdir(path)

    def remove(self, path):
        info = self.stat(path)
        if os.name == "nt" and getattr(info, "st_reparse_tag", 0) == stat.IO_REPARSE_TAG_MOUNT_POINT:
            os.rmdir(path)
        elif stat.S_ISDIR(info.st_mode):
            for name in self.children(path):
                self.remove(self.join(path, name))
            (self.sftp.rmdir if self.sftp else os.rmdir)(path)
        else:
            (self.sftp.remove if self.sftp else os.unlink)(path)

    def copy_entry(self, src, dest, target, progress):
        info = self.stat(src)
        if os.name == "nt" and getattr(info, "st_reparse_tag", 0) == stat.IO_REPARSE_TAG_MOUNT_POINT:
            raise ValueError(f"Копирование точек подключения не поддерживается: {src}")
        if stat.S_ISDIR(info.st_mode):
            dest.mkdir(target)
            return [(src, target, name) for name in self.children(src)]
        elif stat.S_ISREG(info.st_mode):
            if hasattr(dest.sftp, "upload_new"):
                with open(src, "rb") as source:
                    dest.sftp.upload_new(source, target, info.st_size,
                                         lambda n: progress(self.path.basename(src), n, info.st_size))
                return
            reader = self.sftp.open if self.sftp else open
            writer = dest.sftp.open if dest.sftp else open
            with reader(src, "rb") as source:
                with writer(target, "wx" if dest.sftp else "xb") as out:
                    try:
                        total = 0
                        while chunk := source.read(128 * 1024):
                            out.write(chunk)
                            total += len(chunk)
                            progress(self.path.basename(src), total, info.st_size)
                    except Exception:
                        if not getattr(dest.sftp, "staged_writes", False):
                            out.close()
                            (dest.sftp.remove if dest.sftp else os.unlink)(target)
                        raise
        else:
            raise ValueError(f"Копирование ссылок и специальных файлов не поддерживается: {src}")


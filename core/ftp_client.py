"""Passive FTP connections with the same file operations as the SSH backend."""
import ftplib
import os
import posixpath
import re
import socket
import ssl
import stat
from contextlib import contextmanager, suppress
from dataclasses import dataclass
from datetime import datetime, timezone
from threading import Condition
from uuid import uuid4

from core.proxy import connect_proxy
from core.sftp_client import validate_name


@dataclass
class Attributes:
    filename: str
    st_mode: int
    st_size: int
    st_mtime: float
    permissions_known: bool = True


def parse_facts(name, facts):
    kind = facts.get("type", "").lower()
    if name in (".", "..") or kind in ("cdir", "pdir"):
        return None
    validate_name(name)
    mode = {"dir": stat.S_IFDIR, "file": stat.S_IFREG}.get(kind, stat.S_IFLNK)
    permissions = facts.get("unix.mode", "")
    known = bool(re.fullmatch("[0-7]+", permissions))
    if known:
        mode |= int(permissions, 8) & 0o7777
    modified = 0
    with suppress(ValueError, OverflowError, OSError):
        date = datetime.strptime(facts.get("modify", "")[:14], "%Y%m%d%H%M%S")
        modified = date.replace(tzinfo=timezone.utc).timestamp()
    return Attributes(name, mode, int(facts.get("size", 0)), modified, known)


def parse_list(line):
    """Fallback for older servers with Unix or DOS directory listings."""
    if not line.strip() or re.fullmatch(r"total \d+", line):
        return None
    dos = re.fullmatch(r"(\d\d-\d\d-\d{2,4})\s+(\d\d?:\d\d[AP]M)\s+(<DIR>|\d+)\s+(.+)", line, re.I)
    modified = 0
    if dos:
        date, clock, size, name = dos.groups()
        mode = stat.S_IFREG if size.isdigit() else stat.S_IFDIR
        size = int(size) if size.isdigit() else 0
        with suppress(ValueError, OSError, OverflowError):
            fmt = "%m-%d-%Y" if len(date) == 10 else "%m-%d-%y"
            modified = datetime.strptime(date + clock, fmt + "%I:%M%p").timestamp()
    else:
        parts = line.split(None, 8)
        if len(parts) != 9 or len(parts[0]) < 10 or parts[0][0] not in "-dl":
            raise ValueError(f"Неизвестный формат FTP LIST: {line}")
        flags, _, _, _, size, month, day, year, name = parts
        mode = {"-": stat.S_IFREG, "d": stat.S_IFDIR, "l": stat.S_IFLNK}[flags[0]]
        for i, flag in enumerate(flags[1:10]):
            if flag in "rwxts":
                mode |= 1 << (8 - i)
        if flags[3] in "sS":
            mode |= stat.S_ISUID
        if flags[6] in "sS":
            mode |= stat.S_ISGID
        if flags[9] in "tT":
            mode |= stat.S_ISVTX
        if stat.S_ISLNK(mode):
            name = name.split(" -> ", 1)[0]
        with suppress(ValueError, OSError, OverflowError):
            now = datetime.now()
            if ":" in year:
                date = datetime.strptime(f"{now.year} {month} {day} {year}", "%Y %b %d %H:%M")
                if (date - now).days > 1:
                    date = date.replace(year=now.year - 1)
            else:
                date = datetime.strptime(f"{year} {month} {day}", "%Y %b %d")
            modified = date.timestamp()
    if name not in (".", ".."):
        return Attributes(validate_name(name), mode, int(size), modified, not dos)


class PassiveFTP(ftplib.FTP):
    """Keep control and passive data sockets on the same connection route."""
    implicit = False

    def __init__(self, session, **kwargs):
        self.route = session if session.proxy not in ("", "direct") else None
        super().__init__(timeout=session.timeout or 30, encoding="utf-8", **kwargs)

    def connect(self, host, port):
        if not self.route and not self.implicit:
            return super().connect(host, port)
        self.host, self.port = host, port
        raw = (connect_proxy(self.route, host, port, self.timeout) if self.route else
               socket.create_connection((host, port), self.timeout, self.source_address))
        self.af = raw.family
        try:
            self.sock = self.context.wrap_socket(raw, server_hostname=host) if self.implicit else raw
        except Exception:
            raw.close()
            raise
        self.file = self.sock.makefile("r", encoding=self.encoding)
        self.welcome = self.getresp()
        return self.welcome

    def ntransfercmd(self, cmd, rest=None):
        if not self.route:
            return ftplib.FTP.ntransfercmd(self, cmd, rest)
        # Ignore addresses from PASV and the tunnel peer. Use the original FTP host.
        _, port = self.makepasv()
        data = connect_proxy(self.route, self.host, port, self.timeout)
        try:
            if rest is not None:
                self.sendcmd(f"REST {rest}")
            reply = self.sendcmd(cmd)
            if reply.startswith("2"):
                reply = self.getresp()
            if not reply.startswith("1"):
                raise ftplib.error_reply(reply)
            return data, ftplib.parse150(reply) if reply.startswith("150") else None
        except Exception:
            data.close()
            raise


class SecureFTP(PassiveFTP, ftplib.FTP_TLS):
    """Offer the control session to servers requiring TLS session reuse."""
    def ntransfercmd(self, cmd, rest=None):
        if not self._prot_p:
            raise ftplib.error_proto("Для FTPS требуется защищённый канал данных (PROT P).")
        raw, size = super().ntransfercmd(cmd, rest)
        try:
            data = self.context.wrap_socket(raw, server_hostname=self.host,
                                            session=self.sock.session)
        except Exception:
            raw.close()
            raise
        return data, size


class ImplicitFTP(SecureFTP):
    implicit = True


class FTPChannel:
    staged_writes = True

    def __init__(self, session):
        secure = session.protocol == "FTPS"
        if secure:
            context = ssl.create_default_context()
            if session.ca_file:
                context.load_verify_locations(cafile=os.path.expanduser(session.ca_file))
            client_type = ImplicitFTP if session.tls_mode == "implicit" else SecureFTP
            self.ftp = client_type(session, context=context)
        else:
            self.ftp = PassiveFTP(session)
        self.use_mlst = True
        try:
            self.ftp.connect(session.host, session.port)
            # FTP_TLS.login negotiates AUTH TLS before USER/PASS on plain sockets.
            self.ftp.login(session.user or "anonymous", session.password)
            if secure:
                self.ftp.prot_p()
            self.home = self.ftp.pwd()
        except Exception:
            self.close()
            raise

    def close(self):
        self.ftp.close()

    def normalize(self, path):
        self.ftp.cwd(posixpath.join(self.home, path))
        return self.ftp.pwd()

    def listdir_attr(self, path):
        try:
            rows = [parse_facts(name, facts) for name, facts in self.ftp.mlsd(path)]
        except ftplib.error_perm as exc:
            if str(exc)[:3] not in ("500", "501", "502", "504"):
                raise
            lines = []
            self.ftp.retrlines("LIST " + path, lines.append)
            rows = [parse_list(line) for line in lines]
        return [row for row in rows if row is not None]

    def listdir(self, path):
        return [row.filename for row in self.listdir_attr(path)]

    def lstat(self, path):
        parent, name = posixpath.split(path)
        if self.use_mlst:
            try:
                reply = self.ftp.sendcmd("MLST " + path)
            except ftplib.error_perm as exc:
                if str(exc).startswith("550"):
                    # Check the directory too: some servers also use 550 for access denied.
                    pass
                elif str(exc)[:3] in ("500", "501", "502", "504"):
                    self.use_mlst = False
                else:
                    raise
            else:
                for line in reply.splitlines():
                    fields = line.strip().partition(" ")[0].rstrip(";").split(";")
                    facts = dict(part.lower().split("=", 1) for part in fields if "=" in part)
                    if "type" in facts:
                        return parse_facts(name, facts)
        for row in self.listdir_attr(parent):
            if row.filename == name:
                return row
        raise FileNotFoundError(path)

    def mkdir(self, path):
        self.ftp.mkd(path)

    def list_permissions(self, path):
        # MLST/MLSD often omit UNIX.mode. The FTP "perm" fact is not a Unix mode.
        parent, name = posixpath.split(path)
        lines = []
        try:
            self.ftp.retrlines("LIST " + parent, lines.append)
        except ftplib.error_perm:
            return None
        for line in lines:
            with suppress(ValueError):
                row = parse_list(line)
                if row and row.filename == name and row.permissions_known:
                    return stat.S_IMODE(row.st_mode)
        return None

    def chmod(self, path, mode):
        try:
            self.ftp.voidcmd(f"SITE CHMOD {mode:03o} {path}")
        except ftplib.error_perm as exc:
            if str(exc)[:3] in ("500", "502", "504"):
                raise NotImplementedError(f"Сервер не поддерживает SITE CHMOD.\n{exc}") from exc
            raise

    def rmdir(self, path):
        self.ftp.rmd(path)

    def remove(self, path):
        self.ftp.delete(path)

    def rename(self, old, new):
        self.ftp.rename(old, new)

    def getfo(self, path, out):
        self.ftp.retrbinary("RETR " + path, out.write, blocksize=131072)

    def putfo(self, source, path, file_size, confirm=True):
        self.ftp.storbinary("STOR " + path, source, blocksize=131072)
        result = self.lstat(path)
        if confirm and result.st_size != file_size:
            raise OSError(f"Не совпадает размер файла на FTP-сервере: {path}")
        return result

    @contextmanager
    def open(self, path, mode):
        if mode not in ("rb", "wx"):
            raise ValueError(mode)
        writing = mode == "wx"
        if writing:
            self._check_free(path)
            temporary = posixpath.join(posixpath.dirname(path), f"twinscp-{uuid4().hex}.part")
        self.ftp.voidcmd("TYPE I")
        command = "STOR " + temporary if writing else "RETR " + path
        try:
            with self.ftp.transfercmd(command) as sock:
                with sock.makefile("wb" if writing else "rb") as stream:
                    yield stream
                if isinstance(sock, ssl.SSLSocket):
                    sock.unwrap().close()
            self.ftp.voidresp()
            if writing:
                self._check_free(path)
                self.rename(temporary, path)
        except Exception:
            if writing:
                with suppress(*ftplib.all_errors):
                    self.remove(temporary)
            raise

    def _check_free(self, path):
        try:
            self.lstat(path)
        except FileNotFoundError:
            return
        raise FileExistsError(f"Уже существует: {path}")


class FTPClient:
    """FTP requires an independent control connection per simultaneous operation."""
    def __init__(self, session):
        self.session = session
        self.transfer_workers = max(1, session.max_channels - 2)
        self._limit = session.max_channels
        self._idle = []
        self._busy = 0
        self._condition = Condition()

    def _acquire(self):
        with self._condition:
            while True:
                self._condition.wait_for(lambda: self._busy < self._limit)
                if self._idle:
                    channel = self._idle.pop()
                    if channel.ftp.sock is None:
                        continue
                    try:
                        channel.ftp.voidcmd("NOOP")
                    except ftplib.all_errors:
                        channel.close()
                        continue
                else:
                    try:
                        channel = FTPChannel(self.session)
                    except ftplib.error_temp as exc:
                        if not self._busy or not str(exc).startswith("421"):
                            raise
                        self._limit = self._busy
                        continue
                self._busy += 1
                return channel

    def run(self, operation, *, transfer=False):
        channel = self._acquire()
        reusable = False
        try:
            result = operation(channel)
            reusable = True
            return result
        finally:
            with self._condition:
                self._busy -= 1
                if reusable:
                    self._idle.append(channel)
                else:
                    channel.close()
                self._condition.notify_all()

    def close(self):
        with self._condition:
            self._condition.wait_for(lambda: not self._busy)
            while self._idle:
                self._idle.pop().close()

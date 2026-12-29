"""Single-file SCP streams and filesystem operations over SSH exec channels."""
import posixpath
import re
import shlex
import stat
from contextlib import contextmanager, suppress
from uuid import uuid4

import paramiko

from core.sftp_client import SSHClientBase, validate_name


class SCPClient(SSHClientBase):
    def _connect(self):
        super()._connect()
        try:
            self._open_channel()._run("command", "-v", "scp")
        except Exception as exc:
            self._disconnect()
            raise OSError(f"Не удалось проверить доступность scp через SSH: {exc}") from exc

    def _open_channel(self):
        return SCPChannel(self.ssh.get_transport(), self.session.timeout or 30)

    @staticmethod
    def _closed(channel):
        return not channel.transport.is_active()


def _command(*args):
    if any("\0" in arg for arg in args):
        raise ValueError("Недопустимый нулевой байт в команде SSH.")
    return "LC_ALL=C " + shlex.join(args)


def _ack(stream):
    status = stream.read(1)
    if status != b"\0":
        if status in (b"\1", b"\2"):
            raise OSError(stream.readline(4096).decode(errors="replace").strip())
        raise OSError("Сервер не подтвердил передачу SCP.")


class SCPChannel:
    # Each operation owns a fresh exec channel on the shared SSH transport.
    def __init__(self, transport, timeout):
        self.transport = transport
        self.timeout = timeout

    def close(self):
        pass

    @contextmanager
    def _exec(self, command, *, metadata=False):
        with self.transport.open_session(timeout=self.timeout) as channel:
            channel.settimeout(self.timeout)
            channel.set_combine_stderr(metadata)
            channel.exec_command(command)
            with channel.makefile("rb") as stream:
                yield channel, stream

    def _run(self, *args):
        with self._exec(_command(*args), metadata=True) as (channel, stream):
            data = stream.read()
            if channel.recv_exit_status():
                message = data.decode(errors="replace").strip()
                if message.endswith(": No such file or directory"):
                    raise FileNotFoundError(message)
                if message.endswith(": File exists"):
                    raise FileExistsError(message)
                raise OSError(message or "Ошибка выполнения команды SSH.")
            return data

    def normalize(self, path):
        folder = self._run("realpath", "-ze", "--", path).removesuffix(b"\0").decode()
        if not folder.startswith("/") or "\0" in folder:
            raise OSError("Сервер не вернул абсолютный путь к каталогу.")
        return folder

    # NUL delimiters keep whitespace and quotes in names unambiguous.
    _stat = ("stat", r"--printf=%f %s %Y %n\0", "--")

    @staticmethod
    def _attrs(record):
        mode, size, modified, path = record.split(b" ", 3)
        attrs = paramiko.SFTPAttributes()
        attrs.filename = posixpath.basename(path.decode())
        attrs.st_mode = int(mode, 16)
        attrs.st_size = int(size)
        attrs.st_mtime = int(modified)
        return attrs

    def lstat(self, path):
        return self._attrs(self._run(*self._stat, path).removesuffix(b"\0"))

    def listdir_attr(self, path):
        if not path.startswith("/"):
            path = self.normalize(path)
        if not stat.S_ISDIR(self.lstat(path).st_mode):
            raise NotADirectoryError(path)
        data = self._run("find", path, "-mindepth", "1", "-maxdepth", "1",
                         "-exec", *self._stat, "{}", "+")
        return [self._attrs(row) for row in data.split(b"\0") if row]

    def listdir(self, path):
        return [a.filename for a in self.listdir_attr(path)]

    def mkdir(self, path):
        self._run("mkdir", "--", path)

    def rmdir(self, path):
        self._run("rmdir", "--", path)

    def remove(self, path):
        self._run("unlink", "--", path)

    def chmod(self, path, mode):
        self._run("chmod", "--", format(mode, "o"), path)

    def rename(self, old, new):
        # GNU mv -n returns success even when it skipped an existing target.
        self._run("mv", "-nT", "--", old, new)
        try:
            self.lstat(old)
        except FileNotFoundError:
            return
        raise FileExistsError(new)

    @staticmethod
    def _check_path(path):
        validate_name(posixpath.basename(path))
        if "\n" in path or "\r" in path:
            raise ValueError("SCP не поддерживает переносы строк в пути.")

    @contextmanager
    def open(self, path, mode):
        if mode != "rb":
            raise ValueError(mode)
        self._check_path(path)
        with self._exec(_command("scp", "-f", "--", path)) as (channel, stream):
            channel.sendall(b"\0")
            header = stream.readline(8192)
            match = re.fullmatch(rb"C[0-7]{4} ([0-9]{1,20}) [^\n]+\n", header)
            if not match:
                raise OSError("Ошибка SCP: " + header.decode(errors="replace").strip())
            # Never use the server-supplied filename as a local destination.
            channel.sendall(b"\0")
            yield _Reader(channel, stream, int(match[1]))

    def getfo(self, path, out):
        with self.open(path, "rb") as source:
            while chunk := source.read(131072):
                out.write(chunk)

    def upload_new(self, source, path, size, progress):
        self._upload(source, path, size, progress, replace=False)

    def putfo(self, source, path, file_size, confirm=True):
        return self._upload(source, path, file_size, None, replace=True)

    def _upload(self, source, path, size, progress, replace):
        self._check_path(path)
        mode = 0o644
        try:
            info = self.lstat(path)
        except FileNotFoundError:
            pass
        else:
            if not replace:
                raise FileExistsError(path)
            if not stat.S_ISREG(info.st_mode):
                raise ValueError("SCP может заменить только обычный файл.")
            mode = info.st_mode & 0o777
        temp = posixpath.join(posixpath.dirname(path), ".twinscp-" + uuid4().hex)
        try:
            with self._exec(_command("scp", "-t", "--", temp)) as (channel, stream):
                _ack(stream)
                channel.sendall(f"C0600 {size} data\n".encode())
                _ack(stream)
                sent = 0
                while sent < size:
                    chunk = source.read(min(131072, size - sent))
                    if not chunk:
                        raise OSError("Файл уменьшился во время передачи.")
                    channel.sendall(chunk)
                    sent += len(chunk)
                    if progress:
                        progress(sent)
                if source.read(1):
                    raise OSError("Файл увеличился во время передачи.")
                channel.sendall(b"\0")
                _ack(stream)
                channel.shutdown_write()
                if stream.read(1) or channel.recv_exit_status():
                    raise OSError("Ошибка завершения загрузки SCP.")
            result = self.lstat(temp)
            if result.st_size != size:
                raise OSError("Не совпадает размер файла на SCP-сервере.")
            self.chmod(temp, mode)
            if replace:
                self._run("mv", "-fT", "--", temp, path)
            else:
                self.rename(temp, path)
        except Exception:
            with suppress(OSError, paramiko.SSHException):
                self.remove(temp)
            raise
        result.filename = posixpath.basename(path)
        result.st_mode = stat.S_IFREG | mode
        return result


class _Reader:
    def __init__(self, channel, stream, size):
        self.channel = channel
        self.stream = stream
        self.remaining = size
        self.finished = False

    def read(self, size):
        if self.finished or not size:
            return b""
        data = self.stream.read(min(size, self.remaining))
        if not data and self.remaining:
            raise OSError("Передача SCP прервана до конца файла.")
        self.remaining -= len(data)
        if not self.remaining:
            _ack(self.stream)
            self.channel.sendall(b"\0")
            if self.stream.read(1) or self.channel.recv_exit_status():
                raise OSError("Ошибка завершения скачивания SCP.")
            self.finished = True
        return data

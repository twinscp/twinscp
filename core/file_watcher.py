"""One serial editing queue per tab, independent of navigation and F5."""
import hashlib
import os
import posixpath
import shutil
import stat
import sys
import tempfile
from dataclasses import dataclass
from pathlib import Path
from queue import Empty, SimpleQueue
from threading import Event, Lock
from time import monotonic

from PySide6.QtCore import QProcess, QThread, Signal
from watchdog.events import FileSystemEventHandler
from watchdog.observers import Observer

from core.native_transport import NativeTransport
from core.session_store import CONFIG
from core.settings import Settings, close_workspace, temp_root
from core.sftp_client import validate_name

POLL = 0.5
SETTLE = 0.12


def editor_command(path, command=None):
    if command is None:
        command = Settings.load(CONFIG / "settings.json").editor
    if command:
        args = QProcess.splitCommand(command)
        if not args:
            raise ValueError("Пустая команда редактора.")
    else:
        program = shutil.which("code") or shutil.which("gedit")
        if not program and sys.platform == "win32":
            program = shutil.which("notepad.exe")
        if not program and sys.platform == "darwin":
            return ["open", "-e", str(path)]
        if not program:
            raise FileNotFoundError("Укажите команду редактора в ~/.config/twinscp/settings.json")
        args = [program]
    if sys.platform == "win32":
        # Launch the executable directly, without passing filenames through cmd.exe.
        program = Path(shutil.which(args[0]) or args[0])
        if program.name.lower() == "code.cmd":
            program = program.parent.parent / "Code.exe"
        if program.suffix.lower() in (".cmd", ".bat"):
            raise ValueError("Укажите исполняемый файл редактора вместо командного сценария.")
        args[0] = str(program)
    if not any("{file}" in arg for arg in args[1:]):
        args.append("{file}")
    return [arg.replace("{file}", str(path)) for arg in args]


def launch_editor(path, command=None):
    program, *args = editor_command(path, command)
    started, _ = QProcess.startDetached(program, args)
    if not started:
        raise OSError(f"Не удалось запустить редактор {program}")


def signature(path):
    info = path.lstat()
    if not stat.S_ISREG(info.st_mode):
        raise ValueError(f"Ожидался обычный файл: {path}")
    return info.st_ino, info.st_size, info.st_mtime_ns, info.st_ctime_ns


def open_snapshot_source(path):
    if os.name != "nt":
        return path.open("rb")
    import _winapi
    import msvcrt

    # Allow the editor to rename the source while a snapshot is being read.
    share_read_write_delete = 1 | 2 | 4
    handle = _winapi.CreateFile(str(path), _winapi.GENERIC_READ, share_read_write_delete,
                                0, _winapi.OPEN_EXISTING, 0, 0)
    try:
        fd = msvcrt.open_osfhandle(handle, os.O_RDONLY | os.O_BINARY)
    except OSError:
        _winapi.CloseHandle(handle)
        raise
    return os.fdopen(fd, "rb")


class DigestWriter:
    """Fingerprint the transferred bytes without rereading the file after each transfer."""
    def __init__(self, stream):
        self.stream = stream
        self.digest = hashlib.sha256()

    def write(self, data):
        self.digest.update(data)
        return self.stream.write(data)


@dataclass
class Document:
    local: Path
    version: tuple
    digest: bytes
    pending: tuple | None = None
    due: float = 0
    last_error: str | None = None
    dirty: bool = False
    manual: bool = False


class Changes(FileSystemEventHandler):
    def __init__(self, wake):
        self.wake = wake
        self.tracked = set()
        self.changed = set()
        self.lock = Lock()

    def track(self, path):
        with self.lock:
            self.tracked.add(os.path.normcase(path))

    def take_changes(self):
        with self.lock:
            changed, self.changed = self.changed, set()
            return changed

    def on_any_event(self, event):
        if event.is_directory or event.event_type not in ("created", "modified", "moved", "deleted", "closed"):
            return
        # Ignore the editor's staging files and our own transfer snapshots.
        with self.lock:
            paths = {os.path.normcase(p) for p in (event.src_path, event.dest_path) if p}
            self.changed.update(paths & self.tracked)
            if self.changed:
                self.wake.set()


class FileWatcher(QThread):
    uploaded = Signal(str, object)
    error = Signal(str)
    opened = Signal(str, object)
    unsent = Signal(object)

    def __init__(self, client, parent=None, *, settings=None):
        super().__init__(parent)
        self.client = client
        self.settings = settings or Settings()
        self.flush = Event()
        self.unsent_paths = []
        self.requests = SimpleQueue()
        self.wake = Event()
        self.changes = Changes(self.wake)
        self.stopping = Event()
        self.documents = {}
        self.root = None
        self.observer = None

    def edit(self, path, remote):
        self.requests.put((path, remote))
        self.wake.set()

    def stop(self):
        self.stopping.set()
        self.wake.set()

    def apply_settings(self, settings):
        self.settings = settings
        self.wake.set()

    def upload_changes(self):
        self.flush.set()
        self.wake.set()

    def _workspace(self):
        if self.root is None:
            self.root = Path(tempfile.mkdtemp(prefix="edit-", dir=temp_root()))
            try:
                observer = Observer()
                observer.schedule(self.changes, str(self.root), recursive=True)
                observer.start()
                self.observer = observer
            except (OSError, RuntimeError):
                # Polling remains active when the OS watch limit is reached.
                pass
        return self.root

    def _open(self, path, remote):
        if not remote:
            local = Path(path)
        elif path in self.documents:
            local = self.documents[path].local
            if not local.is_file():
                raise FileNotFoundError(f"Рабочая копия отсутствует: {local}")
        else:
            name = validate_name(posixpath.basename(path), local=True)
            folder = self._workspace() / hashlib.sha256(path.encode()).hexdigest()
            folder.mkdir(exist_ok=True)
            local = folder / name
            if isinstance(self.client, NativeTransport):
                self.client.download(path, local)
                with local.open("rb") as source:
                    digest = hashlib.file_digest(source, "sha256").digest()
            else:
                with local.open("xb") as out:
                    try:
                        writer = DigestWriter(out)
                        self.client.run(lambda sftp: sftp.getfo(path, writer))
                    except Exception:
                        out.close()
                        local.unlink(missing_ok=True)
                        raise
                digest = writer.digest.digest()
            self.documents[path] = Document(local, signature(local), digest)
            self.changes.track(local)
        if not self.stopping.is_set():
            launch_editor(local, self.settings.editor)
            self.opened.emit(path, local)

    def _upload(self, path, doc, version):
        # A later save must never modify the bytes already being transferred.
        # A private directory gives the Rust worker a stable, reopenable path
        # even on Windows, where TemporaryFile is delete-on-close.
        with tempfile.TemporaryDirectory(dir=self.root) as tmp, (Path(tmp) / "snapshot").open("x+b") as snapshot:
            writer = DigestWriter(snapshot)
            with open_snapshot_source(doc.local) as source:
                shutil.copyfileobj(source, writer)
            if signature(doc.local) != version:
                self.wake.set()
                return
            size = snapshot.tell()
            snapshot.seek(0)

            def send(sftp):
                info = sftp.lstat(path)
                if not stat.S_ISREG(info.st_mode or 0):
                    raise ValueError("Удалённый путь больше не указывает на обычный файл.")
                return sftp.putfo(snapshot, path, file_size=size, confirm=True)

            if isinstance(self.client, NativeTransport):
                attrs = self.client.upload(path, snapshot.name)
            else:
                attrs = self.client.run(send)
        doc.version = version
        doc.digest = writer.digest.digest()
        doc.last_error = None
        doc.dirty = False
        doc.manual = False
        self.uploaded.emit(path, attrs)
        # Detect saves made during the upload even if watchdog missed the event.
        self.wake.set()

    def _scan(self, final_check=False):
        delay = POLL
        changed = self.changes.take_changes()
        if self.flush.is_set():
            self.flush.clear()
            for doc in self.documents.values():
                doc.manual = doc.dirty
        for path, doc in self.documents.items():
            try:
                try:
                    current = signature(doc.local)
                except FileNotFoundError:
                    # An editor may unlink the original just before replacing it.
                    doc.pending = None
                    continue
                if current == doc.version and not doc.manual and current != doc.pending:
                    doc.pending = None
                    # A same-size save within one filesystem tick can leave all stat
                    # fields unchanged. Only verify content on a notification or close.
                    if doc.dirty or not (final_check or os.path.normcase(doc.local) in changed):
                        continue
                    with open_snapshot_source(doc.local) as source:
                        if hashlib.file_digest(source, "sha256").digest() == doc.digest:
                            continue
                if not self.settings.auto_upload and not doc.manual:
                    doc.dirty = True
                    doc.last_error = None
                    doc.version = current
                    doc.pending = None
                    continue
                now = monotonic()
                if current != doc.pending:
                    doc.pending = current
                    doc.due = now + SETTLE
                if now < doc.due:
                    delay = min(delay, doc.due - now)
                    continue
                self._upload(path, doc, current)
                doc.pending = None
            except Exception as exc:
                # Report a failed revision once; retry on the next save.
                if doc.pending is not None:
                    doc.version = doc.pending
                    doc.pending = None
                if doc.last_error != str(exc):
                    self.error.emit(f"Не удалось загрузить {path}\n{exc}\nРабочая копия: {doc.local}")
                doc.last_error = str(exc)
                doc.dirty = True
                doc.manual = False
        paths = [str(d.local) for d in self.documents.values() if d.dirty]
        if paths != self.unsent_paths:
            self.unsent_paths = paths
            self.unsent.emit(paths)
        return delay

    def run(self):
        checked_close = False
        try:
            while True:
                self.wake.clear()
                stopping = self.stopping.is_set()
                if not stopping:
                    try:
                        path, remote = self.requests.get_nowait()
                    except Empty:
                        pass
                    else:
                        try:
                            self._open(path, remote)
                        except Exception as exc:
                            self.error.emit(f"Не удалось открыть {path}\n{exc}")
                        if not self.requests.empty():
                            self.wake.set()
                delay = self._scan(final_check=stopping and not checked_close)
                checked_close = stopping
                if stopping and not any(d.pending for d in self.documents.values()) and not self.wake.is_set():
                    break
                self.wake.wait(delay)
        finally:
            if self.observer:
                self.observer.stop()
                self.observer.join()
            if self.root:
                # The upload error already included the recovery path for failed uploads.
                self.unsent.emit([str(d.local) for d in self.documents.values()
                                  if d.dirty and d.last_error is None])
                synced = [doc.local.parent for doc in self.documents.values() if not doc.dirty]
                try:
                    close_workspace(self.root, synced, bool(self.unsent_paths), self.settings.retention_days)
                except OSError as exc:
                    self.error.emit(f"Не удалось пометить каталог для очистки: {exc}")

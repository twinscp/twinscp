"""Transport and editor services for the Qt Quick main window.

The QML process owns the presentation, tab order and selection. SessionJobs
routes work to a Rust transport and editor queue per tab.
No Widgets main window, trees, splitter or tab bar are created in this mode.
"""
import json
import os
import posixpath
import stat
from datetime import datetime
from types import SimpleNamespace

from PySide6.QtCore import QEvent, QProcess, QTimer, Signal, Slot
from PySide6.QtWidgets import QApplication, QDialog, QMessageBox, QWidget

from core.native_transport import NativeTransport
from ui.commander_pane import file_date, file_size
from ui.main_window import Job, SessionJobs
from ui.native_dialogs import native_executable, native_process
from ui.native_manager import ManagerHost
from ui.native_storage import edit_preferences, load_preferences


def encode(value):
    return json.dumps(value, ensure_ascii=False, allow_nan=False, separators=(",", ":")).encode()


def metadata(entry):
    return dict(name=entry.name, size=entry.size, modified=entry.modified,
                date=file_date(entry.modified), mode=entry.mode, hidden=entry.hidden,
                permissions_known=entry.permissions_known)


class Directory:
    """Map a selection back to a checked snapshot, even during navigation."""

    def __init__(self, page, remote):
        self.page = page
        self.remote = remote
        self.path = posixpath if remote else os.path
        self.folder = ""
        self.entries = []
        self.revision = 0
        self.current = None
        self.names = []

    def send(self, op, **params):
        self.page.send(op, remote=self.remote, revision=self.revision, **params)

    def show_listing(self, result):
        self.folder, self.entries, batch = result
        self.revision += 1
        self.current = None
        self.names = []
        self.send("listing", path=self.folder, parent=self.path.dirname(self.folder) != self.folder,
                  rows=batch)

    def failed(self, message):
        self.send("failed", message=message, path=self.folder)

    def update_file(self, path, attrs):
        self.patch(path, attrs=attrs)

    def update_permissions(self, path, mode):
        self.patch(path, mode=mode)

    def patch(self, path, *, attrs=None, mode=None):
        folder, name = self.path.split(path)
        if folder != self.folder:
            return
        for i, entry in enumerate(self.entries):
            if entry.name != name:
                continue
            if attrs is not None:
                entry.size = attrs.st_size
                entry.modified = attrs.st_mtime or 0
            if mode is not None:
                entry.mode = stat.S_IFMT(entry.mode) | mode
                entry.permissions_known = True
            self.send("patch", index=i, rows=encode(metadata(entry)))
            return

    def entry(self, index):
        if type(index) is not int or not 0 <= index < len(self.entries):
            raise ValueError("Выделение устарело. Выберите файлы заново.")
        return self.entries[index]

    def current_entry(self):
        return self.current

    def selected(self):
        return self.names

    def select(self, selection):
        index = selection["current"]
        self.current = self.entry(index) if index is not None else None
        self.names = [self.entry(i).name for i in selection["selected"]]

    def navigate(self, message):
        kind = message["kind"]
        if kind == "up":
            if not self.folder:
                return
            path = self.path.dirname(self.folder)
        elif kind == "refresh":
            path = self.folder or message["text"]
        elif kind == "address":
            path = message["text"]
            if path and not path.startswith("~"):
                path = self.path.join(self.folder, path)
        elif kind == "child":
            entry = self.entry(message["index"])
            if not (entry.directory or stat.S_ISLNK(entry.mode)):
                return
            path = self.path.join(self.folder, entry.name)
        else:
            return
        self.page.load(self, path)


class NativeSession(SessionJobs):
    """Own only the work and secondary dialog lifetimes of one native tab."""

    worker_event = Signal(object)

    def __init__(self, host, tab, session):
        super().__init__(session, host.settings,
                         transport=NativeTransport(session, host.settings, native_executable()))
        self.worker_event.connect(self.on_worker_event)
        self.client.notify = self.worker_event.emit
        self.editing = False
        self.host = host
        self.tab = tab
        self.left = Directory(self, False)
        self.right = Directory(self, True)
        self.status.connect(self.report)
        self.uploaded.connect(host.uploaded)
        self.edit_error.connect(host.edit_error)
        self.closed.connect(host.retired)

    def start(self, session):
        local, remote = self.host.store.last_folders(session)
        self.send("open", name=session.name, protocol=session.protocol,
                  tooltip=f"{session.protocol} · {session.user}@{session.host}:{session.port}",
                  localPath=local or session.local, remotePath=remote or session.remote)
        self.load(self.left, session.local, previous=local)
        self.load(self.right, session.remote, previous=remote)

    @staticmethod
    def prepare_listing(result):
        # Runs in the existing listing job, not on the Python GUI thread.
        path, entries = result
        return path, entries, encode([metadata(e) for e in entries])

    def send(self, op, **params):
        if not self.closing:
            self.host.send(op, tab=self.tab, **params)

    def report(self):
        self.send("status", message=self.status_message,
                  busy=self.busy, percent=self.percent, unsent="\n".join(self.unsent))

    def changeEvent(self, event):
        super().changeEvent(event)
        if event.type() == QEvent.EnabledChange and hasattr(self, "host"):
            # The separate Qt Quick permissions dialog is modal to the workspace.
            self.host.block(self, not self.isEnabled())

    def chmod(self, pane):
        self.change_mode(pane, pane.current_entry())

    def editor_options(self):
        return dict(editor=self.settings.editor, auto_upload=self.settings.auto_upload,
                    retention_days=self.settings.retention_days)

    def apply_settings(self, settings):
        self.settings = settings
        if self.editing:
            self.client.post("editor", action=dict(kind="configure", settings=self.editor_options()))

    def open_file(self, pane, view):
        entry = pane.current_entry()
        if not entry or not stat.S_ISREG(entry.mode):
            self.message = "Выберите обычный файл"
            self.report()
            return
        path = pane.path.join(pane.folder, entry.name)
        if view:
            self.enqueue(Job(lambda: self.client.request("preview", path=path, remote=pane.remote),
                             "Открытие файла…", lambda data: self.send("preview", **data)))
        else:
            self.editing = True
            self.client.post("editor", action=dict(kind="open", path=path, remote=pane.remote,
                                                   settings=self.editor_options()))

    @Slot(object)
    def on_worker_event(self, data):
        if data["event"] == "unsent":
            self.on_unsent(data["paths"])
        elif data["event"] == "uploaded":
            attrs = data["attrs"]
            self.upload_finished(data["path"], SimpleNamespace(st_size=attrs["size"],
                                                               st_mtime=attrs["modified"]))
        elif data["event"] == "error":
            self.edit_error.emit(data["message"])

    def handle(self, request):
        if request["op"] == "release":
            self.client.post("release", token=request["token"])
            return
        if request["op"] == "upload":
            if self.editing:
                self.client.post("editor", action=dict(kind="flush"))
            return
        pane, other = (self.right, self.left) if request["remote"] else (self.left, self.right)
        if (request["revision"] != pane.revision or
                (request.get("key") == 5 and request["destination"] != other.revision)):
            self.message = "Каталог изменился. Повторите операцию."
            self.report()
            return
        if request["op"] == "navigate":
            pane.navigate(request)
        elif request["op"] == "action":
            key = request["key"]
            if key not in range(3, 10) or (key == 8 and request.get("confirmed") is not True):
                return
            pane.select(request["selection"])
            self.perform(key, pane, value=request.get("value", ""), confirmed=key == 8)


class WorkspaceHost(QWidget):
    """Invisible owner for the remaining PySide dialogs and asynchronous jobs."""

    settings_changed = Signal()

    def __init__(self, store):
        super().__init__()
        self.store = store
        self.settings_path = store.path.with_name("settings.json")
        self.settings = load_preferences(self.settings_path, self)
        self.pages = {}
        self.retiring = set()
        self.blockers = set()
        self.serial = 0
        self.exiting = False
        self.disconnected = False
        self.saving = False
        self.exit_code = 0
        self.process = native_process(self)
        self.process.readyReadStandardOutput.connect(self.receive)
        self.process.finished.connect(self.finished)
        self.process.errorOccurred.connect(self.error)
        QApplication.instance().installEventFilter(self)

    def start(self):
        self.process.start(native_executable(), ["--workspace"])

    def send(self, op, *, rows=None, **data):
        if self.disconnected:
            return
        # A tab separates the opaque listing from the small control message.
        # JSON escapes tabs and line breaks inside paths and filenames.
        frame = encode(dict(op=op, **data))
        if rows is not None:
            frame += b"\t" + rows
        self.process.write(frame + b"\n")

    def block(self, owner, enabled):
        previous = bool(self.blockers)
        if enabled:
            self.blockers.add(owner)
        else:
            self.blockers.discard(owner)
        if previous != bool(self.blockers):
            self.send("modal", blocked=bool(self.blockers))

    def eventFilter(self, obj, event):
        if isinstance(obj, QDialog) and event.type() in (QEvent.Show, QEvent.Hide):
            if obj.isModal() or obj in self.blockers:
                self.block(obj, event.type() == QEvent.Show)
        return False

    def publish_settings(self):
        prefs = self.settings
        self.send("settings", hidden=prefs.show_hidden, natural=prefs.natural_sort,
                  foldersByName=prefs.folders_by_name, bytes=prefs.size_in_bytes,
                  swap=prefs.swap_panels, view=prefs.double_click == "view",
                  wrapText=prefs.wrap_text, fontSize=prefs.font_size, tabWidth=prefs.tab_width,
                  fitImage=prefs.fit_image, retentionDays=prefs.retention_days)

    def configure(self, parent, *, proxy=False):
        owner = object()
        self.block(owner, True)
        try:
            settings = edit_preferences(self.settings_path, self.settings, proxy)
        except OSError as exc:
            QMessageBox.warning(parent, "Настройки", str(exc))
            return False
        finally:
            self.block(owner, False)
        if settings is None:
            return False
        self.settings = settings
        self.publish_settings()
        for page in self.pages.values():
            page.apply_settings(self.settings)
        self.settings_changed.emit()
        return True

    def manager(self):
        self.block(self, True)
        ManagerHost(self).start()

    def manager_finished(self, session):
        if session and not self.exiting:
            self.open_session(session)
        self.block(self, False)
        if not self.pages:
            self.shutdown([])

    def open_session(self, session):
        self.serial += 1
        page = NativeSession(self, self.serial, session)
        self.pages[self.serial] = page
        page.start(session)
        return page

    def uploaded(self, path, size):
        self.send("uploaded", message=f"[{datetime.now():%H:%M:%S}] Загружено: {path} ({file_size(size)})")

    def edit_error(self, message):
        self.notice("TwinSCP — редактирование", message)

    def notice(self, title, message):
        if self.disconnected:
            QMessageBox.warning(self, title, message)
        else:
            self.send("notice", title=title, message=message)

    @Slot()
    def receive(self):
        while self.process.canReadLine():
            try:
                request = json.loads(bytes(self.process.readLine()))
                self.handle(request)
            except (TypeError, ValueError, KeyError, OSError) as exc:
                QMessageBox.warning(self, "TwinSCP", str(exc))

    def handle(self, request):
        if self.exiting:
            return
        op = request["op"]
        if op == "ready":
            self.publish_settings()
            self.manager()
        elif op == "exit":
            self.shutdown(request["order"])
        elif op == "manager" and not self.blockers:
            self.manager()
        elif op == "settings" and not self.blockers:
            self.configure(self)
        elif op == "close":
            self.retire(request["tab"])
            self.save_history()
        elif op in ("navigate", "action", "upload", "release") and request["tab"] in self.pages:
            self.pages[request["tab"]].handle(request)

    def retire(self, tab):
        page = self.pages.pop(tab, None)
        if page is None:
            return
        self.retiring.add(page)
        page.shutdown()
        session = page.client.session
        if not any(p.client.session.connection_key == session.connection_key for p in self.pages.values()):
            self.store.remember_folders(session, page.left.folder, page.right.folder)

    def save_history(self):
        if self.store.pending:
            # The storage adapter pumps Qt events while it waits for Rust.
            # A connection may finish closing before the save returns.
            self.saving = True
            try:
                self.store.save()
            except OSError as exc:
                QMessageBox.warning(self, "Не удалось запомнить каталоги", str(exc))
            finally:
                self.saving = False

    def retired(self):
        page = self.sender()
        if page.unsent:
            self.notice("TwinSCP — локальные копии",
                        "Изменения не отправлены. Рабочие копии сохранены на диске.\n\n"
                        + "\n".join(page.unsent))
        self.retiring.discard(page)
        page.deleteLater()
        if self.exiting and not self.retiring and not self.saving:
            QTimer.singleShot(0, self.finish_exit)

    def shutdown(self, order):
        if not self.exiting:
            self.exiting = True
            for tab in [*order, *self.pages]:
                self.retire(tab)
            self.save_history()
        self.finish_exit()

    def finish_exit(self):
        if self.retiring or self.saving:
            return
        if self.disconnected:
            QApplication.instance().exit(self.exit_code)
        else:
            self.send("bye")

    def error(self, error):
        if error == QProcess.FailedToStart:
            self.finished(-1, QProcess.CrashExit)

    def finished(self, code, status):
        self.disconnected = True
        if code or status != QProcess.NormalExit:
            self.exit_code = 1
            QMessageBox.warning(self, "TwinSCP", "Ошибка главного окна Rust/Qt. Проверьте установку Qt.")
        self.shutdown([])

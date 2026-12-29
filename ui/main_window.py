import stat
from collections.abc import Callable
from dataclasses import dataclass
from datetime import datetime
from typing import Protocol

from PySide6.QtCore import QThreadPool, Qt, QTimer, Signal
from PySide6.QtGui import QKeySequence, QShortcut
from PySide6.QtWidgets import (
    QHBoxLayout, QInputDialog, QMainWindow, QMessageBox, QProgressBar, QPushButton,
    QSplitter, QTabWidget, QVBoxLayout, QWidget,
)

from core.client import create_client, permissions
from core.file_watcher import FileWatcher
from core.native_transport import NativeTransport
from core.sftp_client import Files, UnknownHost
from core.transfers import copy_batch
from ui.chmod_dialog import ChmodDialog
from ui.commander_pane import ACTIONS, CommanderPane, file_size
from ui.native_dialogs import open_native
from ui.session_manager import SessionManager, confirm_host
from ui.settings_dialog import SettingsDialog, load_preferences
from ui.viewer_dialog import Preview, ViewerDialog, load_preview
from ui.worker import Events, Task


class ListingTarget(Protocol):
    def failed(self, message: str) -> None: ...


@dataclass
class Job:
    work: Callable
    title: str
    done: Callable | None = None
    pane: ListingTarget | None = None


class SessionJobs(QWidget):
    """Shared connection, viewer and transfer lifecycle. No tab or panel widgets."""
    closed = Signal()
    status = Signal()
    uploaded = Signal(str, object)
    edit_error = Signal(str)

    def __init__(self, session, settings, *, transport=None):
        super().__init__()
        self.client = transport if transport is not None else create_client(session, settings)
        self.settings = settings
        self.editor = None
        self.unsent = []
        self.pool = QThreadPool(self)
        self.pool.setMaxThreadCount(2)
        self.events = Events(self)
        self.events.done.connect(self.finish)
        self.copy_events = Events(self)
        self.copy_events.done.connect(self.copy_finished)
        self.copy_events.progress.connect(self.progress)
        self.transferring = False
        self.copy_message = ""
        self.pending = []
        self.working = self.closing = False
        self.message = ""
        self.percent = 0

    @property
    def busy(self):
        return self.working or self.transferring

    @property
    def status_message(self):
        if self.transferring:
            return self.copy_message
        if self.unsent:
            return f"Не отправлено файлов: {len(self.unsent)}"
        return self.message

    def apply_settings(self, settings):
        self.settings = settings
        for viewer in self.findChildren(ViewerDialog):
            viewer.apply_settings(settings)
        if self.editor is not None:
            self.editor.apply_settings(settings)

    def enqueue(self, job):
        if not self.closing:
            self.pending.append(job)
            self.advance()

    def load(self, pane, path, *, previous=""):
        remote = pane.remote

        def work():
            if isinstance(self.client, NativeTransport):
                result = self.client.listing(remote, path, previous)
            elif remote:
                result = self.client.run(lambda channel: Files(channel).listing(path, previous=previous))
            else:
                result = Files().listing(path, previous=previous)
            return self.prepare_listing(result)
        self.enqueue(Job(work, "Чтение каталога…", pane.show_listing, pane))

    @staticmethod
    def prepare_listing(result):
        return result

    def advance(self):
        if self.working:
            return
        if self.closing:
            if self.transferring or self.editor is not None:
                return
            self.pool.start(Task(self.client.close, self.events))
            self.working = True
            self.cleaning = True
            return
        if self.pending:
            self.working = True
            self.job = self.pending.pop(0)
            self.message = self.job.title
            self.pool.start(Task(self.job.work, self.events))
        self.status.emit()

    def progress(self, name, size, total):
        self.copy_message = f"{name}   {file_size(size)}"
        if total is not None:
            self.copy_message += f" / {file_size(total)}"
            self.percent = int(size * 100 / max(total, 1))
        self.status.emit()

    def start_copy(self, remote, src, dst, names, destination):
        self.transferring = True
        self.copy_destination = destination, dst
        self.copy_message = "Копирование…"
        self.percent = 0

        def work():
            if isinstance(self.client, NativeTransport):
                self.client.request("copy", remote=remote, src=src, dst=dst, names=names,
                                    progress=self.copy_events.progress.emit)
            else:
                copy_batch(self.client, remote, src, dst, names, self.copy_events.progress.emit)

        self.pool.start(Task(work, self.copy_events))
        self.status.emit()

    def copy_finished(self, result, error):
        self.transferring = False
        self.percent = 0
        if self.closing:
            self.advance()
            return
        pane, path = self.copy_destination
        self.message = "Ошибка копирования" if error else "Копирование завершено"
        # Navigation requested during a transfer always wins over a refresh.
        if (pane.folder == path and not (self.working and self.job.pane is pane)
                and not any(job.pane is pane for job in self.pending)):
            self.load(pane, path)
        self.status.emit()
        if error:
            QMessageBox.warning(self, "TwinSCP — ошибка копирования", str(error) or type(error).__name__)

    def finish(self, result, error):
        if self.closing:
            if isinstance(result, Preview):
                result.cleanup()
            self.working = False
            if getattr(self, "cleaning", False):
                self.closed.emit()
            else:
                self.advance()
            return
        pane = self.job.pane
        if isinstance(error, UnknownHost):
            if confirm_host(self, self.client, error):
                self.pending.insert(0, self.job)
            else:
                self.message = "Подключение отменено"
                if pane:
                    pane.failed(self.message)
        elif error:
            self.message = str(error) or type(error).__name__
            if pane:
                pane.failed("Ошибка чтения каталога")
            QMessageBox.warning(self, "TwinSCP — ошибка", self.message)
        elif self.job.done:
            self.message = "Готово"
            self.job.done(result)
        else:
            self.message = "Операция завершена"
        self.job = None
        self.working = False
        self.advance()

    def shutdown(self):
        self.closing = True
        self.pending.clear()
        for viewer in self.findChildren(ViewerDialog):
            viewer.close()
        if self.editor is not None:
            self.editor.stop()
        self.advance()

    def editor_finished(self):
        self.editor.deleteLater()
        self.editor = None
        self.advance()

    def upload_finished(self, path, attrs):
        self.right.update_file(path, attrs)
        self.uploaded.emit(path, attrs.st_size)

    def on_unsent(self, paths):
        self.unsent = paths
        self.status.emit()

    def open_file(self, pane, view):
        entry = pane.current_entry()
        if not entry or not stat.S_ISREG(entry.mode):
            self.message = "Выберите обычный файл"
            self.status.emit()
            return
        path = pane.path.join(pane.folder, entry.name)
        if view:
            client = self.client if pane.remote else None
            self.enqueue(Job(lambda: load_preview(path, client), "Открытие файла…",
                             lambda preview: ViewerDialog(preview, self, self.settings).show()))
            return
        if self.editor is None:
            self.editor = FileWatcher(self.client, self, settings=self.settings)
            self.editor.uploaded.connect(self.upload_finished)
            self.editor.error.connect(self.edit_error)
            self.editor.unsent.connect(self.on_unsent)
            self.editor.finished.connect(self.editor_finished)
            self.editor.start()
        self.editor.edit(path, pane.remote)

    def change_mode(self, pane, entry):
        if not (pane.remote and entry and entry.name != ".."
                and (entry.directory or stat.S_ISREG(entry.mode))):
            self.message = "Выберите файл или каталог на сервере"
            self.status.emit()
            return
        path = pane.path.join(pane.folder, entry.name)

        def mode_request(value=None):
            if isinstance(self.client, NativeTransport):
                return self.client.request("permissions", path=path, mode=value)
            return self.client.run(lambda ch: permissions(ch, path, value))

        def display(mode):
            if mode is not None:
                pane.update_permissions(path, mode)

            def submit(value):
                self.enqueue(Job(lambda: mode_request(value),
                                 "Изменение прав…", lambda applied: pane.update_permissions(path, applied)))

            if open_native(self, {"dialog": "permissions", "path": path, "mode": mode}, submit):
                return
            dialog = ChmodDialog(path, mode, self)
            dialog.setAttribute(Qt.WA_DeleteOnClose)
            dialog.accepted.connect(lambda: submit(dialog.mode))
            dialog.open()

        self.enqueue(Job(mode_request,
                         "Чтение прав…", display))

    def perform(self, key, pane, *, value=None, confirmed=False):
        if self.closing:
            return
        if key in (3, 4):
            self.open_file(pane, key == 3)
            return
        if key == 9:
            self.chmod(pane)
            return
        other = self.left if pane.remote else self.right
        if self.busy or not pane.folder:
            return
        names = pane.selected()
        if key != 7 and not names:
            self.message = "Выберите файл или папку"
            self.status.emit()
            return
        if key == 5 and not other.folder:
            self.message = "Сначала откройте каталог назначения"
            self.status.emit()
            return
        src, dst, remote = pane.folder, other.folder, pane.remote
        if key == 5:
            self.start_copy(remote, src, dst, names, other)
            return
        if key in (6, 7):
            multiple = key == 6 and len(names) > 1
            label = "Каталог назначения" if multiple else "Новое имя или путь"
            if value is None:
                value, ok = QInputDialog.getText(self, ACTIONS[key],
                                                 label if key == 6 else "Имя папки",
                                                 text=names[0] if key == 6 and not multiple else "")
                if not ok:
                    return
            if not value:
                return
        if key == 8 and not confirmed:
            prompt = f"Удалить из {src} без возможности восстановления?\n" + "\n".join(names[:10])
            if len(names) > 10:
                prompt += f"\n… Всего: {len(names)}"
            if QMessageBox.question(self, "Удаление", prompt, QMessageBox.Yes | QMessageBox.No,
                                    QMessageBox.No) != QMessageBox.Yes:
                return

        def execute(channel):
            fs = Files(channel if remote else None)
            if key == 7:
                fs.mkdir(fs.join(src, value))
            elif key == 6:
                target = fs.path.join(src, value)
                for name in names:
                    fs.rename(fs.join(src, name), fs.join(target, name) if multiple else target)
            else:
                for name in names:
                    fs.remove(fs.join(src, name))

        def work():
            if isinstance(self.client, NativeTransport):
                return self.client.request("mutate", remote=remote, path=src, key=key,
                                           names=names, value=value or "")
            if remote:
                return self.client.run(execute)
            return execute(None)

        self.pending.append(Job(work, ACTIONS[key]))
        self.load(pane, pane.folder)


class SessionTab(SessionJobs):
    """Original Widgets presentation used by the direct Python launcher."""

    def __init__(self, session, settings, last_folders=("", "")):
        super().__init__(session, settings)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(4, 4, 4, 0)
        splitter = self.splitter = QSplitter(Qt.Horizontal)
        layout.addWidget(splitter)
        self.left = CommanderPane()
        self.right = CommanderPane(True, session.protocol)
        self.active = self.left
        for pane, other in [(self.left, self.right), (self.right, self.left)]:
            splitter.addWidget(pane)
            pane.navigate.connect(lambda path, p=pane: self.load(p, path))
            pane.switch.connect(other.tree.setFocus)
            pane.focused.connect(lambda p=pane: self.focus_pane(p))
            pane.action.connect(lambda key, p=pane: self.operate(key, p))
        splitter.setSizes([600, 600])
        splitter.setChildrenCollapsible(False)
        self.apply_settings(settings)
        for pane, start, previous in ((self.left, session.local, last_folders[0]),
                                      (self.right, session.remote, last_folders[1])):
            pane.address.setText(previous or start)
            self.load(pane, start, previous=previous)

    def focus_pane(self, pane):
        self.active = pane

    def apply_settings(self, settings, show_hidden=None):
        first = self.right if settings.swap_panels else self.left
        if self.splitter.widget(0) is not first:
            self.splitter.insertWidget(0, first)
        for pane in (self.left, self.right):
            pane.apply_settings(settings, settings.show_hidden if show_hidden is None else show_hidden)
        super().apply_settings(settings)

    def operate(self, key, pane=None):
        self.perform(key, pane or self.active)

    def chmod(self, pane):
        item = pane.tree.currentItem()
        SessionJobs.change_mode(self, pane, item.entry if item else None)


class MainWindow(QMainWindow):
    settings_changed = Signal()

    def __init__(self, store):
        super().__init__()
        self.store = store
        self.settings_path = store.path.with_name("settings.json")
        self.settings = load_preferences(self.settings_path, self)
        self.setWindowTitle("TwinSCP")
        self.resize(1240, 740)
        self.hidden = self.settings.show_hidden
        self.retiring = set()
        self.exiting = False
        self.folders_changed = False
        central = QWidget()
        self.setCentralWidget(central)
        layout = QVBoxLayout(central)
        self.tabs = QTabWidget()
        self.tabs.setTabsClosable(True)
        self.tabs.setMovable(True)
        self.tabs.setDocumentMode(True)
        self.tabs.currentChanged.connect(self.changed)
        self.tabs.tabCloseRequested.connect(self.close_tab)
        plus = QPushButton("+  Новая сессия")
        plus.clicked.connect(self.manager)
        settings = QPushButton("Настройки")
        settings.setToolTip("Настройки приложения (Ctrl+,)")
        settings.clicked.connect(lambda: self.configure(self))
        corner = QWidget()
        controls = QHBoxLayout(corner)
        controls.setContentsMargins(0, 0, 0, 0)
        controls.addWidget(plus)
        controls.addWidget(settings)
        self.tabs.setCornerWidget(corner)
        layout.addWidget(self.tabs)
        buttons = QHBoxLayout()
        layout.addLayout(buttons)
        self.bar = QProgressBar()
        self.bar.setMaximumWidth(200)
        self.send = QPushButton("Загрузить изменения")
        self.send.setFocusPolicy(Qt.NoFocus)
        self.send.clicked.connect(self.upload_changes)
        self.statusBar().addPermanentWidget(self.send)
        self.send.hide()
        self.statusBar().addPermanentWidget(self.bar)
        self.bar.hide()
        self.notice = QTimer(self, singleShot=True)
        self.notice.timeout.connect(self.clear_notice)
        self.statusBar().showMessage("Ctrl+N — новая сессия")

        def add_button(sequence, label, slot):
            button = QPushButton(f"{sequence}   {label}")
            button.setFocusPolicy(Qt.NoFocus)
            buttons.addWidget(button)
            button.clicked.connect(lambda: slot())
            self.shortcut(sequence, slot)

        for key, label in {3: "Просмотр", 4: "Редактировать", **ACTIONS, 9: "Права"}.items():
            add_button(f"F{key}", label, lambda k=key: self.action(k))
        add_button("Alt+F4", "Выход", self.close)
        self.shortcut("Ctrl+N", self.manager)
        self.shortcut("Ctrl+W", lambda: self.close_tab(self.tabs.currentIndex()))
        self.shortcut("Ctrl+H", self.toggle_hidden)
        self.shortcut("Ctrl+,", lambda: self.configure(self))

    def shortcut(self, sequence, slot):
        QShortcut(QKeySequence(sequence), self).activated.connect(slot)

    def manager(self):
        dialog = SessionManager(self.store, self, settings=self.settings)
        dialog.settings_requested.connect(lambda: self.configure(dialog))
        dialog.editor.global_proxy_settings.clicked.connect(lambda: self.configure(dialog, proxy=True))
        if dialog.exec():
            self.open_session(dialog.session)
        elif self.tabs.count() == 0:
            self.close()
        dialog.deleteLater()

    def configure(self, parent, *, proxy=False):
        dialog = SettingsDialog(self.settings, self.settings_path, parent)
        if proxy:
            dialog.nav.setCurrentRow(dialog.proxy_index)
        accepted = dialog.exec()
        if accepted:
            if self.settings.show_hidden != dialog.settings.show_hidden:
                self.hidden = dialog.settings.show_hidden
            self.settings = dialog.settings
            if isinstance(parent, SessionManager):
                parent.apply_settings(self.settings)
            for i in range(self.tabs.count()):
                self.tabs.widget(i).apply_settings(self.settings, self.hidden)
            self.settings_changed.emit()
        dialog.deleteLater()
        return bool(accepted)

    def upload_changes(self):
        page = self.tabs.currentWidget()
        if page and page.editor:
            page.editor.upload_changes()

    def open_session(self, session):
        page = SessionTab(session, self.settings, self.store.last_folders(session))
        page.status.connect(self.update_status)
        page.uploaded.connect(self.show_upload)
        page.edit_error.connect(self.show_edit_error)
        page.closed.connect(self.retired)
        page.left.hidden = page.right.hidden = self.hidden
        index = self.tabs.addTab(page, session.name)
        self.tabs.setTabToolTip(index, f"{session.protocol} · {session.user}@{session.host}:{session.port}")
        self.tabs.setCurrentIndex(index)
        page.left.tree.setFocus()
        return page

    def changed(self, index):
        self.update_status()
        if index >= 0:
            self.tabs.widget(index).active.tree.setFocus()

    def show_upload(self, path, size):
        self.notice.start(2000)
        self.statusBar().setStyleSheet("QStatusBar { color: #229954; }")
        self.statusBar().showMessage(
            f"[{datetime.now():%H:%M:%S}] Загружено: {path} ({file_size(size)})")

    def clear_notice(self):
        self.statusBar().setStyleSheet("")
        self.update_status()

    def show_edit_error(self, message):
        QMessageBox.warning(self, "TwinSCP — редактирование", message)

    def update_status(self):
        page = self.tabs.currentWidget()
        message = page.status_message if page else "Ctrl+N — новая сессия"
        self.send.setVisible(bool(page and page.unsent))
        if page and page.unsent:
            self.send.setToolTip("\n".join(page.unsent))
        if not self.notice.isActive():
            self.statusBar().showMessage(message)
        self.bar.setVisible(bool(page and page.busy))
        if page:
            self.bar.setRange(0, 100 if page.percent else 0)
            self.bar.setValue(page.percent)

    def action(self, key):
        page = self.tabs.currentWidget()
        if page:
            page.operate(key)

    def toggle_hidden(self):
        self.hidden = not self.hidden
        for i in range(self.tabs.count()):
            page = self.tabs.widget(i)
            for pane in (page.left, page.right):
                pane.hidden = self.hidden
                if pane.folder:
                    pane.render(preserve=True)

    def close_tab(self, index):
        page = self.tabs.widget(index)
        if not page:
            return
        self.tabs.removeTab(index)
        self.retiring.add(page)
        page.shutdown()
        # Snapshot visible folders now. Asynchronous disconnects can finish out of order.
        session = page.client.session
        if not any(self.tabs.widget(i).client.session.connection_key == session.connection_key
                   for i in range(self.tabs.count())):
            self.folders_changed |= self.store.remember_folders(session, page.left.folder, page.right.folder)
        # Batch all profiles into one atomic write on application exit.
        if self.folders_changed and (not self.exiting or not self.tabs.count()):
            try:
                self.store.save()
                self.folders_changed = False
            except OSError as exc:
                QMessageBox.warning(self, "Не удалось запомнить каталоги", str(exc))

    def retired(self):
        page = self.sender()
        self.retiring.remove(page)
        if page.unsent:
            QMessageBox.information(self, "TwinSCP — локальные копии",
                                    "Изменения не отправлены. Рабочие копии сохранены на диске.\n\n"
                                    + "\n".join(page.unsent))
        page.deleteLater()
        if self.exiting and not self.retiring:
            QTimer.singleShot(0, self.close)

    def closeEvent(self, event):
        self.exiting = True
        while self.tabs.count():
            # When the whole window closes, keep the active tab's position.
            self.close_tab(1 if self.tabs.currentIndex() == 0 and self.tabs.count() > 1 else 0)
        if self.retiring:
            self.setEnabled(False)
            self.statusBar().showMessage("Завершение операций…")
            event.ignore()
        else:
            event.accept()

import os
import posixpath
import re
import stat
from datetime import datetime

from PySide6.QtCore import QEvent, Qt, Signal
from PySide6.QtWidgets import (
    QAbstractItemView, QHBoxLayout, QHeaderView, QLabel, QLineEdit, QMenu,
    QPushButton, QStyle, QTreeWidget, QTreeWidgetItem, QVBoxLayout, QWidget,
)

from core.sftp_client import Entry

ACTIONS = {5: "Копировать", 6: "Переместить / переименовать",
           7: "Создать папку", 8: "Удалить"}


def file_size(value):
    for unit in ["B", "KB", "MB", "GB", "TB"]:
        if value < 1024 or unit == "TB":
            return f"{value} B" if unit == "B" else f"{value:.1f} {unit}"
        value /= 1024


def file_date(timestamp):
    try:
        return datetime.fromtimestamp(timestamp).strftime("%d.%m.%Y %H:%M") if timestamp else ""
    except (OverflowError, OSError, ValueError):
        return ""


class Row(QTreeWidgetItem):
    def __init__(self, entry, pane):
        self.entry = entry
        self.folders_by_name = pane.folders_by_name
        name = entry.name.casefold()
        self.name_key = ([int(part) if i % 2 else part for i, part in enumerate(re.split(r"(\d+)", name))]
                         if pane.natural_sort else name)
        columns = [entry.name, "" if entry.directory else pane.size_text(entry.size), file_date(entry.modified)]
        if pane.remote:
            rights = stat.filemode(entry.mode)[1:] if entry.permissions_known else "—"
            columns.append(rights if entry.name != ".." else "")
        super().__init__(columns)
        self.setTextAlignment(1, Qt.AlignRight | Qt.AlignVCenter)

    def __lt__(self, other):
        tree = self.treeWidget()
        a, b = self.entry, other.entry

        def rank(e):
            return 0 if e.name == ".." else 1 if e.directory else 2

        if rank(a) != rank(b):
            if tree.header().sortIndicatorOrder() == Qt.DescendingOrder:
                return rank(a) > rank(b)
            return rank(a) < rank(b)

        column = tree.sortColumn()
        if column == 0 or (a.directory and self.folders_by_name):
            return self.name_key < other.name_key
        return (a.size, a.modified, a.mode)[column - 1] < (b.size, b.modified, b.mode)[column - 1]


class CommanderPane(QWidget):
    navigate = Signal(str)
    action = Signal(int)
    switch = Signal()
    focused = Signal()

    def __init__(self, remote=False, protocol="SFTP"):
        super().__init__()
        self.remote = remote
        self.double_click_key = 4
        self.path = posixpath if remote else os.path
        self.folder = ""
        self.entries = []
        self.hidden = False
        self.natural_sort = self.folders_by_name = self.size_in_bytes = False
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        bar = QHBoxLayout()
        layout.addLayout(bar)
        bar.addWidget(QLabel(protocol if remote else "Локально"))
        self.address = QLineEdit()
        self.address.returnPressed.connect(self.enter_path)
        bar.addWidget(self.address)
        for label, fn in [("..", self.up), ("Обновить", self.refresh)]:
            button = QPushButton(label)
            button.clicked.connect(fn)
            bar.addWidget(button)
        tree = self.tree = QTreeWidget()
        layout.addWidget(tree)
        tree.setHeaderLabels(["Имя", "Размер", "Изменён"] + (["Права"] if remote else []))
        tree.setRootIsDecorated(False)
        tree.setUniformRowHeights(True)
        tree.setAlternatingRowColors(True)
        tree.setSelectionMode(QAbstractItemView.ExtendedSelection)
        tree.header().setStretchLastSection(False)
        tree.header().setSectionResizeMode(0, QHeaderView.Stretch)
        tree.setColumnWidth(1, 84)
        tree.setColumnWidth(2, 145)
        tree.setSortingEnabled(True)
        tree.sortByColumn(0, Qt.AscendingOrder)
        tree.itemDoubleClicked.connect(self.double_click)
        tree.setContextMenuPolicy(Qt.CustomContextMenu)
        tree.customContextMenuRequested.connect(self.menu)
        tree.installEventFilter(self)
        self.address.installEventFilter(self)
        self.summary = QLabel("Загрузка…")
        layout.addWidget(self.summary)

    def size_text(self, size):
        return str(size) if self.size_in_bytes else file_size(size)

    def apply_settings(self, settings, show_hidden):
        self.double_click_key = 3 if settings.double_click == "view" else 4
        options = (show_hidden, settings.natural_sort, settings.folders_by_name, settings.size_in_bytes)
        if options != (self.hidden, self.natural_sort, self.folders_by_name, self.size_in_bytes):
            if self.size_in_bytes != settings.size_in_bytes:
                self.tree.setColumnWidth(1, 128 if settings.size_in_bytes else 84)
            self.hidden, self.natural_sort, self.folders_by_name, self.size_in_bytes = options
            if self.folder:
                self.render(preserve=True)

    def enter_path(self):
        path = self.address.text()
        if path and not path.startswith("~"):
            path = self.path.join(self.folder, path)
        self.navigate.emit(path)

    def refresh(self):
        self.navigate.emit(self.folder or self.address.text())

    def up(self):
        if self.folder:
            self.navigate.emit(self.path.dirname(self.folder))

    def double_click(self, row, column):
        if stat.S_ISREG(row.entry.mode):
            self.tree.setCurrentItem(row)
            self.action.emit(self.double_click_key)
        else:
            self.activate(row)

    def activate(self, row, column=0):
        if row.entry.name == "..":
            self.up()
        elif row.entry.directory or stat.S_ISLNK(row.entry.mode):
            self.navigate.emit(self.path.join(self.folder, row.entry.name))

    def selected(self):
        return [r.entry.name for r in self.tree.selectedItems() if r.entry.name != ".."]

    def update_permissions(self, path, mode):
        folder, name = self.path.split(path)
        if folder != self.folder:
            return
        for entry in self.entries:
            if entry.name == name:
                entry.mode = stat.S_IFMT(entry.mode) | mode
                entry.permissions_known = True
                for row in self.tree.findItems(name, Qt.MatchExactly):
                    row.setText(3, stat.filemode(entry.mode)[1:])
                break

    def update_file(self, path, attrs):
        folder, name = self.path.split(path)
        if folder != self.folder:
            return
        for entry in self.entries:
            if entry.name == name:
                entry.size = attrs.st_size
                entry.modified = attrs.st_mtime or 0
                for row in self.tree.findItems(name, Qt.MatchExactly):
                    row.setText(1, self.size_text(entry.size))
                    row.setText(2, file_date(entry.modified))
                break

    def show_listing(self, result):
        self.folder, self.entries = result
        self.address.setText(self.folder)
        self.render()

    def failed(self, message):
        self.summary.setText(message)
        if self.folder:
            self.address.setText(self.folder)

    def current_entry(self):
        row = self.tree.currentItem()
        return row.entry if row else None

    def render(self, preserve=False):
        tree = self.tree
        current = tree.currentItem().text(0) if preserve and tree.currentItem() else None
        selected = set(self.selected()) if preserve else set()
        scroll = tree.verticalScrollBar().value()
        focus = None
        tree.setSortingEnabled(False)
        tree.clear()
        entries = [e for e in self.entries if self.hidden or
                   not (e.hidden or e.name.startswith("."))]
        self.summary.setText(f"Папок: {sum(e.directory for e in entries)}    "
                             f"Файлов: {sum(not e.directory for e in entries)}")
        if self.path.dirname(self.folder) != self.folder:
            entries.insert(0, Entry("..", stat.S_IFDIR, 0, 0))
        for entry in entries:
            row = Row(entry, self)
            row.setIcon(0, self.style().standardIcon(
                QStyle.SP_DirIcon if entry.directory else QStyle.SP_FileIcon))
            tree.addTopLevelItem(row)
            if entry.name == current:
                focus = row
            if entry.name in selected:
                row.setSelected(True)
        tree.setSortingEnabled(True)
        if focus:
            tree.setCurrentItem(focus, 0, tree.selectionModel().SelectionFlag.NoUpdate)
            tree.verticalScrollBar().setValue(scroll)
        elif tree.topLevelItemCount():
            tree.setCurrentItem(tree.topLevelItem(0))

    def menu(self, pos):
        item = self.tree.itemAt(pos)
        if item and item is not self.tree.currentItem():
            self.tree.setCurrentItem(item)
        menu = QMenu(self)
        regular = bool(item and stat.S_ISREG(item.entry.mode))
        menu.addAction("Просмотр\tF3", lambda: self.action.emit(3)).setEnabled(regular)
        menu.addAction("Редактировать\tF4", lambda: self.action.emit(4)).setEnabled(regular)
        menu.addSeparator()
        for key, title in ACTIONS.items():
            menu.addAction(f"{title}\tF{key}", lambda k=key: self.action.emit(k))
        if self.remote:
            menu.addSeparator()
            rights = menu.addAction("Свойства / Права (Chmod)\tF9", lambda: self.action.emit(9))
            rights.setEnabled(bool(item and item.entry.name != ".." and (regular or item.entry.directory)))
        menu.exec(self.tree.viewport().mapToGlobal(pos))

    def eventFilter(self, obj, event):
        if event.type() == QEvent.FocusIn:
            self.focused.emit()
        if obj is self.tree and event.type() == QEvent.KeyPress:
            key = event.key()
            if key == Qt.Key_Delete:
                self.action.emit(8)
                return True
            if key in (Qt.Key_Tab, Qt.Key_Backtab) and not event.modifiers() & Qt.ControlModifier:
                self.switch.emit()
                return True
            if key == Qt.Key_Backspace:
                self.up()
                return True
            row = self.tree.currentItem()
            if row and key in (Qt.Key_Return, Qt.Key_Enter):
                self.activate(row)
                return True
            if row and key in (Qt.Key_Space, Qt.Key_Insert):
                row.setSelected(not row.isSelected())
                return True
        return super().eventFilter(obj, event)

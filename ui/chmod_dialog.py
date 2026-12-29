import stat

from PySide6.QtCore import QRegularExpression, Qt
from PySide6.QtGui import QFontDatabase, QRegularExpressionValidator
from PySide6.QtWidgets import (
    QCheckBox, QDialog, QDialogButtonBox, QGridLayout, QHBoxLayout, QLabel,
    QLineEdit, QVBoxLayout,
)


class ChmodDialog(QDialog):
    def __init__(self, path, mode, parent=None):
        super().__init__(parent)
        self.setWindowTitle("TwinSCP — Права доступа")
        self.setMinimumWidth(435)
        layout = QVBoxLayout(self)
        layout.setSpacing(14)
        name = QLabel()
        name.setTextFormat(Qt.PlainText)
        name.setText(path)
        name.setWordWrap(True)
        name.setTextInteractionFlags(Qt.TextSelectableByMouse)
        layout.addWidget(name)
        if mode is None:
            hint = QLabel("Сервер не сообщил текущие права. Укажите новый режим вручную.")
            hint.setWordWrap(True)
            layout.addWidget(hint)
        grid = QGridLayout()
        grid.setVerticalSpacing(10)
        layout.addLayout(grid)
        for col, title in enumerate(("Чтение (r)", "Запись (w)", "Выполнение (x)"), 1):
            grid.addWidget(QLabel(title), 0, col, Qt.AlignCenter)
        self.checks = {}
        for row, title in enumerate(("Владелец", "Группа", "Остальные"), 1):
            grid.addWidget(QLabel(title), row, 0)
            for column, bit in enumerate((4, 2, 1), 1):
                mask = bit << (3 * (3 - row))
                box = self.checks[mask] = QCheckBox()
                box.setAccessibleName(f"{title} — {'rwx'[column - 1]}")
                box.clicked.connect(self.from_checks)
                grid.addWidget(box, row, column, Qt.AlignCenter)
        self.octal = QLineEdit()
        self.octal.setMaxLength(4)
        self.octal.setMaximumWidth(85)
        self.octal.setValidator(QRegularExpressionValidator(QRegularExpression("[0-7]{3,4}"), self))
        self.octal.setPlaceholderText("0644")
        self.octal.setToolTip("Три или четыре восьмеричные цифры. Старший разряд задаёт особые биты.")
        label = QLabel("Режим")
        label.setBuddy(self.octal)
        self.symbolic = QLabel()
        font = QFontDatabase.systemFont(QFontDatabase.FixedFont)
        self.symbolic.setFont(font)
        self.octal.setFont(font)
        line = QHBoxLayout()
        line.addWidget(label)
        line.addWidget(self.octal)
        line.addSpacing(8)
        line.addWidget(self.symbolic)
        line.addStretch()
        layout.addLayout(line)
        self.buttons = QDialogButtonBox(QDialogButtonBox.Apply | QDialogButtonBox.Cancel)
        self.apply_button = self.buttons.button(QDialogButtonBox.Apply)
        self.apply_button.setText("Применить")
        self.apply_button.setDefault(True)
        self.apply_button.clicked.connect(self.accept)
        self.buttons.button(QDialogButtonBox.Cancel).setText("Отмена")
        self.buttons.rejected.connect(self.reject)
        layout.addWidget(self.buttons)
        self.mode = mode
        self.octal.textChanged.connect(self.from_octal)
        if mode is None:
            self.from_octal("")
        else:
            self.octal.setText(f"{mode:04o}")
        self.octal.setFocus()
        self.octal.selectAll()

    def from_octal(self, text):
        valid = self.octal.hasAcceptableInput()
        self.apply_button.setEnabled(valid)
        if not valid:
            self.symbolic.setText("Три или четыре цифры от 0 до 7")
            return
        self.mode = int(text, 8)
        self.symbolic.setText(stat.filemode(self.mode)[1:])
        for mask, box in self.checks.items():
            box.setChecked(bool(self.mode & mask))

    def from_checks(self):
        special = (self.mode or 0) & 0o7000
        value = special | sum(bit for bit, box in self.checks.items() if box.isChecked())
        self.octal.setText(f"{value:04o}")

    def accept(self):
        if self.octal.hasAcceptableInput():
            super().accept()


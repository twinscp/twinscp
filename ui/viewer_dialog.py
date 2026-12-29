"""Read-only previews. Only the worker creates/reads the remote snapshot."""
import codecs
import tempfile
from dataclasses import dataclass
from pathlib import Path

from PySide6.QtCore import Qt, Signal
from PySide6.QtGui import QFontDatabase, QImage, QImageReader, QPainter, QPixmap, QShortcut
from PySide6.QtWidgets import (
    QDialog, QGraphicsScene, QGraphicsView, QHBoxLayout, QLabel, QPlainTextEdit,
    QPushButton, QVBoxLayout,
)

from core.native_transport import NativeTransport
from core.settings import Settings, temp_root
from ui.commander_pane import file_size

IMAGE_TYPES = {".png", ".jpg", ".jpeg", ".gif", ".webp", ".bmp", ".svg", ".ico"}
PAGE_LENGTH = 256 * 1024


@dataclass
class Preview:
    path: str
    local: Path
    size: int
    image: QImage | None = None
    encoding: str = "utf-8-sig"
    text: str = ""
    next_offset: int | None = None
    temporary: tempfile.TemporaryDirectory | None = None

    def read_page(self, offset):
        with self.local.open("r", encoding=self.encoding, errors="replace") as stream:
            stream.seek(offset)
            self.text = stream.read(PAGE_LENGTH)
            end = stream.tell()
            self.next_offset = end if stream.read(1) else None

    def cleanup(self):
        if self.temporary:
            self.temporary.cleanup()
            self.temporary = None


def read_image(local, path):
    reader = QImageReader(str(local))
    try:
        if Path(path).suffix.lower() not in IMAGE_TYPES and not reader.canRead():
            return None
        reader.setAutoTransform(True)
        image = reader.read()
        if image.isNull():
            raise ValueError(f"Не удалось открыть изображение {path}\n{reader.errorString()}")
        return image
    finally:
        # Release Qt's file handle before Windows removes the snapshot, even on failure.
        del reader


def load_preview(path, client=None):
    """Run on a worker; no QPixmap or widgets are created here."""
    temp = None
    try:
        if client:
            temp = tempfile.TemporaryDirectory(prefix="view-", dir=temp_root())
            local = Path(temp.name) / "preview"
            if isinstance(client, NativeTransport):
                client.download(path, local)
            else:
                with local.open("xb") as out:
                    client.run(lambda channel: channel.getfo(path, out))
        else:
            local = Path(path)
        preview = Preview(path, local, local.stat().st_size, temporary=temp)
        preview.image = read_image(local, path)
        if preview.image is None:
            with local.open("rb") as stream:
                start = stream.read(65536)
            if start.startswith((codecs.BOM_UTF32_LE, codecs.BOM_UTF32_BE)):
                preview.encoding = "utf-32"
            elif start.startswith((codecs.BOM_UTF16_LE, codecs.BOM_UTF16_BE)):
                preview.encoding = "utf-16"
            else:
                try:
                    codecs.getincrementaldecoder("utf-8-sig")().decode(start)
                except UnicodeDecodeError:
                    preview.encoding = "cp1251"
            preview.read_page(0)
        if preview.next_offset is None:
            preview.cleanup()
        return preview
    except Exception:
        if temp:
            temp.cleanup()
        raise


class ImageView(QGraphicsView):
    zoom_changed = Signal(float)

    def __init__(self, image):
        super().__init__()
        self.setScene(QGraphicsScene(self))
        pixmap = QPixmap.fromImage(image)
        pixmap.setDevicePixelRatio(1)
        self.scene().addPixmap(pixmap)
        self.setRenderHint(QPainter.SmoothPixmapTransform)
        self.setDragMode(QGraphicsView.ScrollHandDrag)
        self.setTransformationAnchor(QGraphicsView.AnchorUnderMouse)
        self.fitting = True

    def fit(self):
        self.fitting = True
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.setVerticalScrollBarPolicy(Qt.ScrollBarAlwaysOff)
        self.fitInView(self.sceneRect(), Qt.KeepAspectRatio)
        self.zoom_changed.emit(self.transform().m11())

    def zoom(self, factor):
        self.fitting = False
        self.setHorizontalScrollBarPolicy(Qt.ScrollBarAsNeeded)
        self.setVerticalScrollBarPolicy(Qt.ScrollBarAsNeeded)
        ratio = max(0.001, min(64, factor)) / self.transform().m11()
        self.scale(ratio, ratio)
        self.zoom_changed.emit(self.transform().m11())

    def wheelEvent(self, event):
        delta = event.angleDelta().y() or event.pixelDelta().y()
        if delta:
            self.zoom(self.transform().m11() * (1.2 if delta > 0 else 1 / 1.2))
            event.accept()

    def resizeEvent(self, event):
        super().resizeEvent(event)
        if self.fitting:
            self.fit()


class ViewerDialog(QDialog):
    def __init__(self, preview, parent=None, settings=None):
        super().__init__(parent)
        self.setAttribute(Qt.WA_DeleteOnClose)
        self.preview = preview
        self.destroyed.connect(preview.cleanup)
        self.setWindowTitle(f"{preview.path} — Просмотр · TwinSCP")
        screen = self.screen().availableGeometry()
        self.resize(min(900, int(screen.width() * .85)), min(640, int(screen.height() * .85)))
        layout = QVBoxLayout(self)
        bar = QHBoxLayout()
        layout.addLayout(bar)
        self.info = QLabel()
        bar.addWidget(self.info)
        bar.addStretch()
        QShortcut("Esc", self).activated.connect(self.reject)

        def button(label, slot):
            control = QPushButton(label)
            control.setAutoDefault(False)
            control.clicked.connect(slot)
            bar.addWidget(control)
            return control

        if preview.image is not None:
            image = preview.image
            self.info.setText(f"{image.width()} × {image.height()} px    ·    {file_size(preview.size)}")
            self.view = ImageView(image)
            scale = QLabel()
            self.view.zoom_changed.connect(lambda z: scale.setText(f"{z * 100:.0f}%"))
            bar.addWidget(scale)
            button("По размеру окна", self.view.fit)
            button("100%", lambda: self.view.zoom(1))
            layout.addWidget(self.view)
            self.view.setFocus()
        else:
            self.text = QPlainTextEdit()
            self.text.setReadOnly(True)
            self.offsets = [0]
            self.previous = button("Назад", lambda: self.turn(-1))
            self.next = button("Далее", lambda: self.turn(1))
            layout.addWidget(self.text)
            self.show_page()
            self.text.setFocus()
        button("Закрыть", self.reject)
        self.apply_settings(settings or Settings())

    def apply_settings(self, settings):
        if self.preview.image is not None:
            if getattr(self, "fit_default", None) != settings.fit_image:
                self.fit_default = settings.fit_image
                if self.fit_default:
                    self.view.fit()
                else:
                    self.view.zoom(1)
            return
        self.text.setLineWrapMode(QPlainTextEdit.WidgetWidth if settings.wrap_text else QPlainTextEdit.NoWrap)
        font = QFontDatabase.systemFont(QFontDatabase.FixedFont)
        if settings.font_size:
            font.setPointSize(settings.font_size)
        self.text.setFont(font)
        self.text.setTabStopDistance(self.text.fontMetrics().horizontalAdvance(" ") * settings.tab_width)

    def turn(self, direction):
        if direction == 1:
            self.offsets.append(self.preview.next_offset)
        else:
            self.offsets.pop()
        try:
            self.preview.read_page(self.offsets[-1])
        except OSError as exc:
            self.info.setText(str(exc))
            self.previous.setEnabled(False)
            self.next.setEnabled(False)
            return
        self.show_page()

    def show_page(self):
        p = self.preview
        label = "UTF-8" if p.encoding == "utf-8-sig" else p.encoding.upper()
        info = f"{label}    ·    {file_size(p.size)}    ·    Только чтение"
        paged = p.next_offset is not None or len(self.offsets) > 1
        self.previous.setVisible(paged)
        self.next.setVisible(paged)
        self.previous.setEnabled(len(self.offsets) > 1)
        self.next.setEnabled(p.next_offset is not None)
        self.info.setText(info + (f"    ·    Страница {len(self.offsets)}" if paged else ""))
        self.text.setPlainText(p.text)


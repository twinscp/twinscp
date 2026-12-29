import sys
from pathlib import Path

from PySide6.QtCore import QDir, QThreadPool, QTimer
from PySide6.QtWidgets import QApplication, QMessageBox

from core.session_store import Store
from core.settings import expire_copies
from ui.native_storage import NativeStore
from ui.main_window import MainWindow
from ui.native_workspace import WorkspaceHost


def apply_input_style(app):
    if sys.platform != "win32":
        return
    QDir.addSearchPath("twinscp", str(Path(__file__).resolve().parent / "ui" / "icons"))
    app.setStyleSheet("""
        QToolButton#connectionSection {
            border: none;
            background: transparent;
            color: palette(window-text);
            padding: 3px;
        }
        QToolButton#connectionSection:hover, QToolButton#connectionSection:focus {
            color: #3182ce;
        }
        QLineEdit, QSpinBox, QComboBox {
            background: palette(base);
            border: 1px solid palette(mid);
            border-radius: 5px;
            padding: 4px 7px;
        }
        QLineEdit:focus, QSpinBox:focus, QComboBox:focus {
            border-color: #3182ce;
        }
        QComboBox::drop-down, QSpinBox::up-button, QSpinBox::down-button {
            border: none;
            width: 20px;
            background: transparent;
        }
        QComboBox::down-arrow, QSpinBox::down-arrow {
            image: url(twinscp:down.svg);
        }
        QSpinBox::up-arrow {
            image: url(twinscp:up.svg);
        }
        QSpinBox QLineEdit, QComboBox QLineEdit {
            border: none;
            padding: 0;
            background: transparent;
        }
    """)


def main():
    app = QApplication(sys.argv)
    if len(sys.argv) == 3 and sys.argv[1] == "--native-dialogs":
        app.setProperty("nativeDialogs", sys.argv[2])
    app.setApplicationName("TwinSCP")
    app.setOrganizationName("TwinSCP")
    apply_input_style(app)
    try:
        store = NativeStore() if app.property("nativeDialogs") else Store()
    except (OSError, ValueError, TypeError, KeyError, AttributeError) as exc:
        QMessageBox.critical(None, "TwinSCP — ошибка чтения sessions.json", str(exc))
        return 1
    try:
        window = WorkspaceHost(store) if isinstance(store, NativeStore) else MainWindow(store)
    except (OSError, ValueError) as exc:
        QMessageBox.critical(None, "TwinSCP — ошибка чтения settings.json", str(exc))
        return 1

    def cleanup():
        days = window.settings.retention_days
        QThreadPool.globalInstance().start(lambda: expire_copies(days))

    if isinstance(window, WorkspaceHost):
        app.setQuitOnLastWindowClosed(False)
        window.start()
    else:
        timer = QTimer(window)
        timer.timeout.connect(cleanup)
        timer.start(3600_000)
        window.settings_changed.connect(cleanup)
        cleanup()
        window.show()
        QTimer.singleShot(0, window.manager)
    return app.exec()


if __name__ == "__main__":
    sys.exit(main())

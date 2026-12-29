from PySide6.QtCore import QObject, QRunnable, Signal


class Events(QObject):
    done = Signal(object, object)
    progress = Signal(str, object, object)


class Task(QRunnable):
    def __init__(self, work, events):
        super().__init__()
        self.work = work
        self.events = events

    def run(self):
        try:
            result = self.work()
        except Exception as exc:
            self.events.done.emit(None, exc)
        else:
            self.events.done.emit(result, None)

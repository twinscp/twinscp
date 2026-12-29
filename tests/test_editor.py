import json
import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from core.file_watcher import editor_command, open_snapshot_source


class Editor(unittest.TestCase):
    def test_rename_while_reading(self):
        with tempfile.TemporaryDirectory() as tmp:
            file = Path(tmp) / "name.txt"
            file.write_bytes(b"before")
            temp = file.with_suffix(".tmp")
            temp.write_bytes(b"after")
            with open_snapshot_source(file) as original:
                # Windows MoveFileEx can rename a shared source, but cannot
                # overwrite an open destination. Editors also use backup + rename.
                file.rename(file.with_suffix(".bak"))
                temp.replace(file)
                self.assertEqual(original.read(), b"before")
            self.assertEqual(file.read_bytes(), b"after")

    def test_custom_command(self):
        with tempfile.TemporaryDirectory() as tmp, patch("core.file_watcher.CONFIG", Path(tmp)):
            file = Path(tmp) / "имя файла & test.txt"
            settings = Path(tmp) / "settings.json"
            for cmd in ('example-editor --new "{file}"', "example-editor --new"):
                settings.write_text(json.dumps({"editor": cmd}), encoding="utf-8")
                self.assertEqual(editor_command(file), ["example-editor", "--new", str(file)])

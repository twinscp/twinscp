"""Optional end-to-end check: python -m tests.vscode_smoke (requires VS Code)."""
import json
import tempfile
import time
from pathlib import Path
from unittest.mock import patch

from tests.test_commander import Commander, Qt, QTest
from core import file_watcher
from core.settings import Settings

# Run in a separate VS Code extension host. Use the normal Save command first,
# then force replace-by-rename independent of the installed editor's save strategy.
RUNNER = r"""
const vscode = require('vscode');
const fs = require('fs');
const path = require('path');
const sleep = ms => new Promise(resolve => setTimeout(resolve, ms));
exports.run = async () => {
    const report = path.join(__dirname, "report.json");
    const {local, remote} = require("./paths.json");
    const waitForUpload = async expected => {
        for (let i = 0; i < 250; i++) {
            if (fs.readFileSync(remote, 'utf8') === expected) return;
            await sleep(20);
        }
        throw new Error("Missing upload: " + expected);
    };
    try {
        const document = await vscode.workspace.openTextDocument(local);
        const editor = await vscode.window.showTextDocument(document);
        const inode = fs.statSync(local, {bigint: true}).ino;
        await editor.edit(builder => builder.insert(new vscode.Position(0, 0), 'saved-'));
        await vscode.commands.executeCommand('workbench.action.files.save');
        await waitForUpload('saved-original');
        const replaced = inode !== fs.statSync(local, {bigint: true}).ino;
        let retries = 0;
        for (let i = 1; i <= 50; i++) {
            const text = 'revision-' + i;
            fs.writeFileSync(local + '.tmp', text);
            for (let attempt = 0; ; attempt++) {
                try {
                    fs.renameSync(local + '.tmp', local);
                    break;
                } catch (e) {
                    if (attempt >= 20 || e.code !== 'EPERM') throw e;
                    retries++;
                    await sleep(25);
                }
            }
            await waitForUpload(text);
        }
        fs.writeFileSync(report, JSON.stringify({version: vscode.version, replaced, atomic: 50, retries}));
    } catch (error) {
        fs.writeFileSync(report, JSON.stringify({error: String(error)}));
        throw error;
    }
};
"""


def main():
    case = Commander()
    case.setUp()
    try:
        target = case.remote / "test save.txt"
        target.write_bytes(b"original")
        page = case.open_page()
        with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as tmp:
            base = Path(tmp)
            extension = base / "extension"
            extension.mkdir()
            (extension / "package.json").write_text(json.dumps({
                "name": "twinscp-save-test", "publisher": "local", "version": "0.0.1",
                "engines": {"vscode": "^1.85.0"}, "main": "./runner.js"
            }))
            (extension / "runner.js").write_text(RUNNER)
            report = extension / "report.json"
            args = ["code", "--new-window", "--disable-extensions", "--disable-updates",
                    "--skip-welcome", "--skip-release-notes", "--disable-telemetry",
                    f'--user-data-dir="{base / "profile"}"', f'--extensions-dir="{base / "addons"}"',
                    f'--extensionDevelopmentPath="{extension}"',
                    f'--extensionTestsPath="{extension / "runner.js"}"', '"{file}"']
            (base / "settings.json").write_text(json.dumps({"editor": " ".join(args)}))
            original = file_watcher.launch_editor

            def launch(local, command):
                (extension / "paths.json").write_text(json.dumps({
                    "local": str(local), "remote": str(target)
                }))
                original(local, command)

            uploads = []
            page.uploaded.connect(lambda path, size: uploads.append(size))
            page.apply_settings(Settings.load(base / "settings.json"))
            with patch.object(file_watcher, "launch_editor", launch):
                tree = page.right.tree
                tree.setFocus()
                tree.setCurrentItem(tree.findItems(target.name, Qt.MatchExactly)[0])
                QTest.keyClick(tree, Qt.Key_F4)
                deadline = time.monotonic() + 60
                while not report.exists() and time.monotonic() < deadline:
                    case.app.processEvents()
                    if case.warning.called:
                        raise AssertionError(case.warning.call_args)
                    time.sleep(.02)
                if not report.exists():
                    raise TimeoutError("VS Code did not report a result")
                result = json.loads(report.read_text())
                print(result, flush=True)
                case.assertNotIn("error", result)
                case.wait(lambda: len(uploads) >= 51)
                case.assertEqual(len(uploads), 51)
                case.assertEqual(target.read_bytes(), b"revision-50")
                print("Verified 51 uploads")
                time.sleep(2)  # Allow the isolated test instance to exit.
    finally:
        case.doCleanups()


if __name__ == "__main__":
    main()

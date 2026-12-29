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

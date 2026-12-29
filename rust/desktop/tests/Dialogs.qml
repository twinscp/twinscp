import QtQuick

QtObject {
    id: test

    required property string textPath
    required property string imagePath
    property Viewer textView: Viewer {
        localPath: test.textPath
        original: localPath
        prefs: ({fontSize: 13, tabWidth: 3, wrapText: false})
    }
    property Viewer imageView: Viewer {
        localPath: test.imagePath
        original: localPath
        prefs: ({fitImage: false})
    }
    property int viewerStep: 0
    property Timer previewCheck: Timer {
        repeat: true
        interval: 25
        onTriggered: test.checkViewers()
    }

    function checkViewers() {
        if (imageView.loading || textView.loading)
            return;
        try {
            const text = find(textView.contentItem, "previewText");
            const back = find(textView.contentItem, "previousPage");
            const next = find(textView.contentItem, "nextPage");
            const image = find(imageView.contentItem, "previewImage");
            check(!textView.error && !imageView.error, "preview read error");
            switch (viewerStep++) {
            case 0:
                check(text.readOnly && text.font.pointSize === 13 && text.text.length === 262144, "page size and font");
                check(next.enabled && !back.enabled && textView.description.startsWith("UTF-8"), "page controls");
                check(imageView.description.startsWith("2 × 1 px") && image.zoom === 1, "image dimensions");
                find(imageView.contentItem, "fitImage").click();
                check(image.fit, "fit button");
                image.zoomAt(120, 10, 10);
                check(image.zoom === 64, "zoom limit");
                find(imageView.contentItem, "actualSize").click();
                check(image.zoom === 1, "100% button");
                next.click();
                break;
            case 1:
                check(text.text === "Хвост" && !next.enabled && back.enabled, "next page");
                textView.prefs = {wrapText: true, fontSize: 11, tabWidth: 8};
                check(text.wrapMode === TextEdit.Wrap && text.font.pointSize === 11, "live viewer settings");
                textView.prefs = {wrapText: false};
                back.click();
                break;
            default:
                check(text.text.length === 262144 && !back.enabled && next.enabled, "previous page");
                previewCheck.stop();
                textView.close();
                check(image.grabToImage(test.checkFormats, Qt.size(32, 32)),
                      "capture format fixture");
            }
        } catch (error) {
            console.error(error, error.stack);
            Qt.exit(1);
        }
    }

    property Component sample: Component {
        Viewer {
            id: sampleWindow
            visible: false
            prefs: ({})
            onReleased: Qt.callLater(test.decoded, sampleWindow)
        }
    }

    property var formats: ["png", "jpg", "jpeg", "webp", "bmp", "ico", "gif", "svg", "broken"]
    property int formatIndex: 0
    property int capturedPixels: 0

    function checkFormats(grab) {
        try {
            // grabToImage takes logical pixels. The files store physical pixels.
            capturedPixels = Math.round(32 * imageView.screen.devicePixelRatio);
            for (const ext of formats.slice(0, 6))
                check(grab.saveToFile(imagePath + "." + ext), "Qt image writer for " + ext);
            imageView.close();
            openSample();
        } catch (error) {
            console.error(error);
            Qt.exit(1);
        }
    }

    function openSample() {
        const ext = formats[formatIndex];
        const window = sample.createObject(test, {
            original: "/remote/file." + (ext === "broken" ? "PNG" : ext),
            localPath: imagePath + "." + ext
        });
        check(!!window, "viewer creation for " + ext);
    }

    function decoded(window) {
        try {
            const ext = formats[formatIndex++];
            if (ext === "broken")
                check(window.error.includes("изображение"), "release invalid image");
            else {
                const side = ext === "gif" ? 1 : ext === "svg" ? 32 : capturedPixels;
                const size = side + " × " + side + " px";
                check(!window.error && window.description.startsWith(size),
                      ext + " expected " + size + ", got " + (window.error || window.description));
            }
            window.destroy();
            if (formatIndex < formats.length)
                openSample();
            else
                checkPreferences();
        } catch (error) {
            console.error(error);
            Qt.exit(1);
        }
    }

    property Preferences prefs: Preferences {}
    property Timer waitForSettings: Timer {
        repeat: true
        interval: 25
        onTriggered: {
            if (!test.prefs.visible) {
                Qt.exit(test.prefs.saved ? 0 : 1);
                return;
            }
            if (test.prefs.saving)
                return;
            try {
                const result = test.find(test.prefs.contentItem, "probeResult").text;
                if (!result)
                    return;
                test.check(result.includes("без схемы"), "invalid target rejected without network");
                stop();
                test.prefs.save();
                test.check(test.prefs.saving, "save queued");
                start();
            } catch (error) {
                console.error(error, error.stack);
                Qt.exit(1);
            }
        }
    }

    function checkPreferences() {
        const control = name => find(prefs.contentItem, name);
        check(prefs.section === 3 && !control("proxyHost").enabled, "direct proxy page");
        prefs.section = 0;
        control("swap").click();
        check(prefs.values().swap_panels, "panel toggle");
        prefs.load(true);
        check(!prefs.values().swap_panels && !prefs.values().editor, "restore defaults");
        control("swap").click();
        prefs.section = 1;
        control("defaultProtocol").currentIndex = 3;
        control("defaultTls").currentIndex = 1;
        const port = control("defaultPort");
        check(port.value === 0 && port.displayText.includes("990"), "implicit FTPS standard port");
        port.value = 2222;
        control("defaultProtocol").currentIndex = 0;
        check(port.value === 2222 && !control("defaultTls").visible, "custom port retained");
        control("defaultUser").text = "  Тест  ";
        prefs.section = 2;
        control("defaultConfig").checked = false;
        control("defaultAuth").currentIndex = 2;
        check(!control("defaultConfig").enabled && prefs.values().defaults.use_config, "agent config");
        prefs.section = 4;
        control("editor").editText = 'code "{file}"';
        control("autoUpload").click();
        prefs.section = 5;
        control("wrap").click();
        control("tabWidth").value = 4;
        prefs.section = 3;
        const kind = control("proxyType");
        kind.currentIndex = 1;
        kind.activated(1);
        check(control("proxyPort").value === 8080, "HTTP defaults");
        control("proxyPassword").text = "obsolete";
        control("proxyRemember").checked = true;
        control("proxyHost").text = "proxy.invalid";
        check(!prefs.values().proxy_password && !prefs.values().proxy_remember, "credentials reset on host change");
        control("proxyUser").text = "someone";
        control("proxyPassword").text = "memory-only";
        control("testHost").text = "https://invalid";
        control("testTunnel").click();
        waitForSettings.start();
    }

    property Permissions editor: Permissions {
        filePath: "/srv/site/index.html"
        initialMode: "4755"
    }

    property Permissions unknown: Permissions {
        filePath: "/srv/site/index.html"
        initialMode: ""
    }

    property ImportPaths paths: ImportPaths {}
    property var sent: ({})
    property Workspace workspace: Workspace {
        connectHost: false
        onRequest: data => test.sent = data
    }

    function frame(rows) {
        // The same ArrayBuffer conversion as a QByteArray, with ASCII test data.
        const text = JSON.stringify(rows);
        const bytes = new Uint8Array(text.length);
        for (let i = 0; i < text.length; ++i)
            bytes[i] = text.charCodeAt(i);
        return bytes.buffer;
    }

    function checkWorkspace() {
        const w = workspace;
        const file = (name, size) => ({name: name, size: size, mode: 33188, modified: 0,
                                        date: "", hidden: false, permissions_known: true});
        for (const id of [1, 2]) {
            w.receive({op: "open", tab: id, name: "site", tooltip: "SFTP", protocol: "SFTP",
                       localPath: "", remotePath: ""}, null);
            w.receive({op: "listing", tab: id, remote: false, revision: 1, path: "/local", parent: true},
                      frame([file("10.txt", 37), file("2.txt", 15), file(".hidden", 7)]));
            w.receive({op: "listing", tab: id, remote: true, revision: 3, path: "/remote", parent: false},
                      frame([file("remote.txt", 4)]));
        }
        check(w.count === 2 && w.page.tab === 2, "two live pages");
        check(w.page.local.width > 200 && w.page.local.height > 100, "split layout");
        const command = key => find(w.contentItem, "action" + key);
        for (let key = 3; key <= 9; ++key)
            check(command(key).text.startsWith("F" + key), "command bar F" + key);
        w.receive({op: "modal", blocked: true}, null);
        check(!w.canAct && !command(5).enabled, "modal manager blocks commands");
        w.receive({op: "modal", blocked: false}, null);
        check(w.canAct && command(5).enabled, "closing manager resumes work");
        w.receive({op: "status", tab: 2, message: "", percent: 0, busy: false, unsent: "copy.txt"}, null);
        const upload = find(w.contentItem, "upload");
        check(upload.visible, "manual upload available");
        upload.click();
        check(sent.op === "upload" && sent.tab === 2, "manual upload targets active tab");
        const local = w.page.local;
        check(local.model.summary === "Папок: 0    Файлов: 2", "hidden filter");
        local.model.choose(1, false, false, false);
        local.model.choose(2, true, false, false);
        command(5).click();
        check(sent.tab === 2 && sent.selection.selected.join() === "0,1" && sent.destination === 3,
              "selected identities and destination revision");
        w.receive({op: "settings", hidden: true, swap: true, natural: true, bytes: true, view: true}, null);
        check(w.page.server.x < local.x && local.model.summary === "Папок: 0    Файлов: 3", "swap and hidden");
        check(local.selection().selected.join() === "1,0", "preserve selection across natural sort");
        w.page.serverActive = true;
        w.cycle(false);
        check(w.page.tab === 1 && !w.page.serverActive, "independent active sides");
        w.receive({op: "status", tab: 2, message: "copy", percent: 42, busy: true, unsent: ""}, null);
        check(!w.page.busy, "background progress stays on the correct tab");
        w.cycle(true);
        check(w.page.serverActive && w.page.percent === 42 && w.page.local === local, "restore tab state");
        w.move(1, 0);
        check(w.page.tab === 2 && w.page.local === local, "drag does not recreate panels");
        w.page.server.activate(true);
        check(sent.key === 3 && sent.remote && sent.revision === 3, "double click viewer");
        w.closeTab(1);
        w.receive({op: "status", tab: 1, message: "stale"}, null);
        check(w.page.message === "copy" && sent.op === "close", "late completion ignored");
        w.close();
        check(sent.op === "exit" && sent.order.join() === "2" && w.visible, "wait for disconnects");
        w.receive({op: "bye"}, null);
        check(!w.visible, "acknowledged shutdown");
    }
    property int step: 0
    property SessionManager manager: SessionManager {
        onPendingChanged: if (!pending) Qt.callLater(test.advance)
    }
    property Timer watchdog: Timer {
        running: true
        interval: 60000
        onTriggered: { console.error("Timeout", test.step, test.viewerStep, test.formatIndex); Qt.exit(1); }
    }

    function advance() {
        if (!manager.ready || manager.pending)
            return;
        try {
            const ui = manager.contentItem;
            const form = find(ui, "form");
            const protocol = find(ui, "protocol");
            const tls = find(ui, "tls");
            const port = find(ui, "port");
            const password = find(ui, "passwordInput");
            const host = find(ui, "host");
            const tree = find(ui, "tree");
            switch (step++) {
            case 0:
                check(port.value === 22 && find(ui, "rememberFolders").checked, "initial form");
                manager.submit({op:"folder", folder:"", name:"Работа", rename:false});
                break;
            case 1:
                check(form.directory === "Работа" && tree.count === 1, "new folder");
                password.text = "private-value";
                protocol.currentIndex = 3;
                protocol.activated(3);
                check(!password.text && port.value === 21 && tls.visible, "protocol change");
                tls.currentIndex = 1;
                tls.activated(1);
                check(port.value === 990, "implicit FTPS");
                port.value = 2222;
                protocol.currentIndex = 0;
                protocol.activated(0);
                check(port.value === 2222, "custom port retained");
                const config = find(ui, "config");
                config.click();
                const auth = find(ui, "auth");
                auth.currentIndex = 2;
                check(config.checked && !config.enabled, "SSH agent requires config");
                auth.currentIndex = 0;
                check(!config.checked && config.enabled, "config restored");
                host.text = "example.org";
                password.text = "private-value";
                manager.configure(true);
                break;
            case 2:
                check(host.text === "example.org" && password.text === "private-value", "draft retained");
                find(ui, "probe").click();
                break;
            case 3:
                find(ui, "save").click();
                break;
            case 4:
                check(manager.selection && tree.count === 2, "new session");
                find(ui, "clone").click();
                break;
            case 5: {
                check(tree.count === 3 && find(ui,"name").text === "example.org (2)", "clone");
                const search = find(ui, "search");
                search.text = "(2)";
                check(tree.count === 2, "filter retains ancestor");
                search.clear();
                const row = tree.model[1];
                manager.choose(row.id, row.folder, true);
                break;
            }
            default:
                check(!manager.visible, "login closes manager");
                run();
            }
        } catch (error) {
            console.error(error, error.stack);
            Qt.exit(1);
        }
    }

    function find(item, name) {
        if (item.objectName === name)
            return item;
        for (const child of item.children) {
            const found = find(child, name);
            if (found)
                return found;
        }
        return null;
    }

    function check(ok, description) {
        if (!ok)
            throw new Error(description);
    }

    function run() {
        try {
            checkWorkspace();
            const form = editor.contentItem;
            const digits = find(form, "octal");
            check(digits.text === "4755", "initial mode");
            find(form, "bit8").click();
            check(digits.text === "4754", "checkbox must preserve setuid");
            digits.clear();
            digits.insert(0, "644");
            digits.textEdited();
            check(find(form, "symbolic").text === "rw-r--r--", "symbolic mode");
            check(!find(form, "bit5").checked, "checkbox after editing");

            const from = find(paths.contentItem, "source");
            from.text = "C:/Projects";
            paths.submit();
            check(find(paths.contentItem, "pathError").visible, "incomplete path rule");

            const empty = unknown.contentItem;
            const apply = find(empty, "apply");
            check(!apply.enabled, "unknown mode must require explicit input");
            const zero = find(empty, "octal");
            zero.insert(0, "0000");
            zero.textEdited();
            check(apply.enabled, "explicit zero is valid");
            apply.click();
            previewCheck.start();
        } catch (error) {
            console.error(error);
            Qt.exit(1);
        }
    }

    Component.onCompleted: Qt.callLater(advance)
}

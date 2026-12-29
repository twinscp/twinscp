import QtQuick

QtObject {
    id: test

    property Permissions editor: Permissions {
        filePath: "/srv/site/index.html"
        initialMode: "4755"
    }

    property Permissions unknown: Permissions {
        filePath: "/srv/site/index.html"
        initialMode: ""
    }

    property ImportPaths paths: ImportPaths {}
    property int step: 0
    property SessionManager manager: SessionManager {
        onPendingChanged: if (!pending) Qt.callLater(test.advance)
    }
    property Timer watchdog: Timer {
        running: true
        interval: 15000
        onTriggered: { console.error("Manager timeout at step", test.step); Qt.exit(1); }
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
            Qt.exit(0);
        } catch (error) {
            console.error(error);
            Qt.exit(1);
        }
    }

    Component.onCompleted: Qt.callLater(advance)
}

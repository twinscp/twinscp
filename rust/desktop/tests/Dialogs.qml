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

    Component.onCompleted: Qt.callLater(run)
}

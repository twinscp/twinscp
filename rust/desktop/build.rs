use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    CxxQtBuilder::new_qml_module(
        QmlModule::new("TwinSCP")
            .depend("QtQml.Models")
            .qml_file("qml/Permissions.qml")
            .qml_file("qml/ImportPaths.qml")
            .qml_file("qml/FormField.qml")
            .qml_file("qml/NumberField.qml")
            .qml_file("qml/SecretField.qml")
            .qml_file("qml/SectionHeader.qml")
            .qml_file("qml/ConnectionOptions.qml")
            .qml_file("qml/SessionForm.qml")
            .qml_file("qml/SessionTree.qml")
            .qml_file("qml/SessionManager.qml")
            .qml_file("qml/Workspace.qml")
            .qml_file("qml/Viewer.qml")
            .qml_file("qml/SessionStrip.qml")
            .qml_file("qml/SessionPanels.qml")
            .qml_file("qml/FilePane.qml")
            .qml_file("qml/FileTable.qml")
            .qml_file("qml/FileHeader.qml")
            .qml_file("qml/FilePrompt.qml")
            .qml_file("qml/CommandBar.qml"),
    )
    .qt_module("Network")
    .qt_module("Quick")
    .qrc("controls.qrc")
    .files(["src/bridge.rs", "src/commander.rs", "src/viewer.rs"])
    .build();
}

use cxx_qt_build::{CxxQtBuilder, QmlModule};

fn main() {
    CxxQtBuilder::new_qml_module(
        QmlModule::new("TwinSCP")
            .qml_file("qml/Permissions.qml")
            .qml_file("qml/ImportPaths.qml"),
    )
    .qt_module("Network")
    .qt_module("Quick")
    .qrc("controls.qrc")
    .files(["src/bridge.rs"])
    .build();
}

// Link CXX-Qt's initialization objects directly into each executable on MinGW.
#[path = "../src/bridge.rs"]
#[allow(
    dead_code,
    reason = "this scenario accepts only the permissions dialog"
)]
mod bridge;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bridge::{CHOICE, Choice};
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};

fn main() {
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let failed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&failed);
    let _guard = engine.pin_mut().on_object_creation_failed(move |_, _| {
        flag.store(true, Ordering::Relaxed);
    });
    engine.pin_mut().load_data(
        &QByteArray::from(include_str!("Dialogs.qml")),
        &QUrl::from("qrc:/qt/qml/TwinSCP/qml/Dialogs.qml"),
    );
    assert!(
        !failed.load(Ordering::Relaxed),
        "dialog could not be loaded"
    );
    assert_eq!(app.pin_mut().exec(), 0);
    assert!(matches!(CHOICE.get(), Some(Choice::Permissions(mode)) if mode.bits() == 0));
}

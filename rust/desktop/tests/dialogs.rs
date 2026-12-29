// Link CXX-Qt's initialization objects directly into each executable on MinGW.
#[path = "../src/bridge.rs"]
#[allow(
    dead_code,
    reason = "this scenario accepts only the permissions dialog"
)]
mod bridge;

#[path = "../src/commander.rs"]
mod commander;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bridge::{CHOICE, Choice};
use cxx_qt_lib::{QByteArray, QGuiApplication, QQmlApplicationEngine, QUrl};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::OnceLock};

static STORE: OnceLock<PathBuf> = OnceLock::new();
static LOGIN: OnceLock<Value> = OnceLock::new();

fn host(mut request: Value) -> anyhow::Result<Value> {
    Ok(match request["op"].as_str() {
        Some("start") => json!(STORE.get()),
        Some("credentials" | "probe") => json!({}),
        Some("settings") => Value::Bool(true),
        Some("prepare" | "commit") => Value::Null,
        Some("login") => {
            let _ = LOGIN.set(request["session"].take());
            Value::Null
        }
        _ => anyhow::bail!("unexpected host request"),
    })
}

fn main() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sessions.json");
    STORE.set(path.clone()).unwrap();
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
    assert_eq!(LOGIN.get().unwrap()["host"], "example.org");
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("private-value"));
    let data: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(data["sessions"].as_array().unwrap().len(), 2);
}

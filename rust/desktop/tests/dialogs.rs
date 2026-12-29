// Link CXX-Qt's initialization objects directly into each executable on MinGW.
#[path = "../src/bridge.rs"]
#[allow(
    dead_code,
    reason = "this scenario accepts only the permissions dialog"
)]
mod bridge;

#[path = "../src/commander.rs"]
mod commander;
#[path = "../src/preferences.rs"]
mod preferences;
#[path = "../src/viewer.rs"]
mod viewer;

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bridge::{CHOICE, Choice};
use cxx_qt_lib::{
    QByteArray, QGuiApplication, QMap, QQmlApplicationEngine, QString, QUrl, QVariant,
};
use serde_json::{Value, json};
use std::{path::PathBuf, sync::OnceLock};

// The UI scenario must never access the user's credentials.
#[derive(Default)]
struct NativeVault;
impl twinscp_core::vault::Vault for NativeVault {
    fn get(&self, _: &str, _: &str) -> anyhow::Result<Option<String>> {
        anyhow::bail!("unexpected read")
    }
    fn set(&self, _: &str, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("unexpected write")
    }
    fn delete(&self, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("unexpected deletion")
    }
}

static STORE: OnceLock<PathBuf> = OnceLock::new();
static LOGIN: OnceLock<Value> = OnceLock::new();

fn host(mut request: Value) -> anyhow::Result<Value> {
    Ok(match request["op"].as_str() {
        Some("start") => json!(STORE.get()),
        Some("recall" | "probe") => json!({}),
        Some("settings") => Value::Bool(true),
        Some("cache") => Value::Null,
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
    let settings = tmp.path().join("settings.json");
    assert!(
        preferences::CONFIG
            .set(preferences::Init {
                path: settings.clone(),
                settings: twinscp_core::preferences::Preferences::default(),
                proxy: true,
            })
            .is_ok()
    );
    let mut app = QGuiApplication::new();
    let mut engine = QQmlApplicationEngine::new();
    let failed = Arc::new(AtomicBool::new(false));
    let flag = Arc::clone(&failed);
    let _guard = engine.pin_mut().on_object_creation_failed(move |_, _| {
        flag.store(true, Ordering::Relaxed);
    });
    let text_path = tmp.path().join("текст #1.txt");
    let picture_path = tmp.path().join("image #2");
    let text = format!("{}Хвост", "abcd\txyz".repeat(32768));
    std::fs::write(&text_path, text).unwrap();
    // Portable pixmap with no extension, as in a remote snapshot.
    std::fs::write(&picture_path, b"P3\n2 1\n255\n255 0 0 0 255 0\n").unwrap();
    let mut props = QMap::default();
    for (name, path) in [("textPath", text_path), ("imagePath", picture_path)] {
        props.insert(
            QString::from(name),
            QVariant::from(&QString::from(path.to_str().unwrap())),
        );
    }
    engine.pin_mut().set_initial_properties(&props);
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
    let runtime = preferences::SAVED.get().unwrap();
    assert_eq!(runtime.proxy_password, "memory-only");
    let public = std::fs::read_to_string(settings).unwrap();
    assert!(!public.contains("memory-only"));
    let prefs: Value = serde_json::from_str(&public).unwrap();
    assert_eq!(prefs["defaults"]["user"], "Тест");
    assert_eq!(prefs["defaults"]["port"], 2222);
    assert_eq!(prefs["defaults"]["auth"], "agent");
    assert_eq!(prefs["editor"], r#"code "{file}""#);
    assert_eq!(prefs["auto_upload"], false);
    assert_eq!(prefs["swap_panels"], true);
    assert_eq!(prefs["wrap_text"], true);
    assert_eq!(prefs["tab_width"], 4);
    let text = std::fs::read_to_string(path).unwrap();
    assert!(!text.contains("private-value"));
    let data: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(data["sessions"].as_array().unwrap().len(), 2);
}

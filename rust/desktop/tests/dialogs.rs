include!("support/qt.rs");

use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use bridge::{CHOICE, Choice};
use cxx_qt_lib::{
    QByteArray, QGuiApplication, QMap, QQmlApplicationEngine, QString, QUrl, QVariant,
};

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
    // GIF and SVG use read-only plugins, so the QML test can't use saveToFile.
    let fixture = |ext: &str| tmp.path().join(format!("image #2.{ext}"));
    std::fs::write(
        fixture("gif"),
        b"GIF89a\x01\0\x01\0\x80\0\0\0\0\0\xff\xff\xff,\0\0\0\0\x01\0\x01\0\0\x02\x02D\x01\0;",
    )
    .unwrap();
    std::fs::write(fixture("svg"),
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><circle cx="16" cy="16" r="13"/></svg>"#).unwrap();
    std::fs::write(fixture("broken"), b"invalid").unwrap();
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

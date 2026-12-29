//! Exercise the shipped application and the source QML controls without a user profile.
include!("support/qt.rs");
#[path = "support/compose.rs"]
mod compose;
#[path = "support/editor.rs"]
mod editor;
#[path = "support/ftp.rs"]
mod ftp;
#[path = "support/proxy.rs"]
mod proxy;
#[path = "support/worker.rs"]
mod worker;
use ftp::Site;
use std::fs;
use std::{path::Path, process::Command};
use worker::Worker;

#[test]
fn quick_controls() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/quick");
    let runner = std::env::var_os("QMLTESTRUNNER").unwrap_or_else(|| "qmltestrunner".into());
    let mut command = Command::new(runner);
    command
        .args(["-platform", "offscreen", "-input"])
        .arg(dir)
        .env("QT_QUICK_BACKEND", "software")
        .env("QT_QUICK_CONTROLS_STYLE", "Basic");
    // The offscreen platform looks for fonts inside the Qt SDK on Windows.
    #[cfg(windows)]
    if std::env::var_os("QT_QPA_FONTDIR").is_none()
        && let Some(root) = std::env::var_os("SystemRoot")
    {
        command.env("QT_QPA_FONTDIR", Path::new(&root).join("Fonts"));
    }
    let status = command
        .status()
        .expect("Install Qt Quick Test and add qmltestrunner to PATH or set QMLTESTRUNNER");
    assert!(status.success());
}

#[test]
fn local_navigation_mutation_and_preview_are_offline() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join("local");
    fs::create_dir(&dir).unwrap();
    let site = Site::new();
    let mut w = Worker::new(root, &site.config());
    let file = dir.join("a");
    fs::write(&file, b"local").unwrap();
    let list = |previous: &Path| json!({"op":"list","remote":false,"path":dir,"previous":previous});
    let listing = w.call(list(&dir.join("missing")));
    assert_eq!(listing[1][0]["name"], "a");
    let view = w.call(json!({"op":"preview","remote":false,"path":file}));
    assert_eq!(view["local"], json!(file));
    w.call(json!({"op":"release","token":view["token"]}));
    assert!(file.exists());
    let change = |key: u8, names: &[&str], value: &str| json!({"op":"mutate","remote":false,"key":key,"path":dir,"names":names,"value":value});
    w.call(change(7, &[], "каталог"));
    let folder = dir.join("каталог");
    w.call(change(6, &["a"], "b"));
    assert_eq!(fs::read(dir.join("b")).unwrap(), b"local");
    w.call(change(6, &["b"], folder.join("b").to_str().unwrap()));
    assert_eq!(w.call(list(&folder))[1][0]["name"], "b");
    w.call(change(8, &["каталог"], ""));
    assert!(!folder.exists());
    w.close();
    assert_eq!(site.state().commands, Vec::<String>::new());
}

#[test]
fn legacy_list_conflict_and_unsupported_chmod() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    site.state().legacy = true;
    let mut w = Worker::new(tmp.path(), &site.config());
    let list = w.call(json!({"op":"list","remote":true,"path":"/","previous":"/missing"}));
    assert_eq!(list[1][0]["name"], "test file.txt");
    assert_eq!(list[1][0]["size"], 6);
    let path = "/test file.txt";
    assert_eq!(w.call(json!({"op":"permissions","path":path})), 0o644);
    let denied = w.reply(json!({"op":"permissions","path":path,"mode":0o600}));
    assert!(denied["error"].as_str().unwrap().contains("SITE CHMOD"));
    fs::write(tmp.path().join("test file.txt"), "replacement").unwrap();
    for remote in [false, true] {
        let (src, dst) = if remote {
            (json!("/"), json!(tmp.path()))
        } else {
            (json!(tmp.path()), json!("/"))
        };
        assert!(
            w.reply(
                json!({"op":"copy","src":src,"dst":dst,"names":["test file.txt"],"remote":remote})
            )["error"]
                .is_string()
        );
    }
    w.close();
    assert_eq!(
        fs::read(tmp.path().join("test file.txt")).unwrap(),
        b"replacement"
    );
    assert_eq!(site.state().writes, Vec::<Vec<u8>>::new());
}

#[test]
fn remote_snapshot_released_or_dropped_at_eof() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut w = Worker::new(tmp.path(), &site.config());
    let request = json!({"op":"preview","remote":true,"path":"/test file.txt"});
    let first = w.call(request.clone());
    let second = w.call(request);
    let path = Path::new(first["local"].as_str().unwrap());
    assert_eq!(fs::read(path).unwrap(), b"before");
    w.call(json!({"op":"release","token":first["token"]}));
    assert!(!path.exists());
    let other = Path::new(second["local"].as_str().unwrap());
    assert!(other.exists());
    w.close();
    assert!(!other.exists());
}

#[test]
fn disconnected_channel_is_not_reused() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut config = site.config();
    config["max_channels"] = 1.into();
    let mut w = Worker::new(tmp.path(), &config);
    let probe = json!({"op":"probe"});
    assert_eq!(w.call(probe.clone()), "/");
    site.state().disconnect = true;
    assert!(w.reply(probe.clone())["error"].is_string());
    assert_eq!(w.call(probe), "/");
    w.close();
    assert_eq!(
        site.state()
            .commands
            .iter()
            .filter(|c| *c == "USER")
            .count(),
        2
    );
}

#[test]
fn ftps_never_downgrades() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut s = site.config();
    s["protocol"] = "FTPS".into();
    let mut w = Worker::new(tmp.path(), &s);
    assert!(
        w.reply(json!({"op":"probe"}))["error"]
            .as_str()
            .unwrap()
            .contains("534")
    );
    w.close();
    assert_eq!(site.state().commands, ["AUTH"]);
}

#[test]
fn unavailable_proxy_never_retries_direct() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut s = site.config();
    s["proxy_host"] = "127.0.0.1".into();
    s["proxy_port"] = 0.into();
    for kind in ["HTTP", "SOCKS4", "SOCKS5"] {
        s["proxy"] = kind.into();
        let mut w = Worker::new(tmp.path(), &s);
        assert!(w.reply(json!({"op":"probe"}))["error"].is_string());
        w.close();
    }
    assert_eq!(site.state().commands, Vec::<String>::new());
}

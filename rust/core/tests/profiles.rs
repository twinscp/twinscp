//! Persistent compatibility cases from earlier `TwinSCP` profiles.
use serde_json::{Value, json};
use std::fs;
use twinscp_core::{preferences::Preferences, storage::request};

#[test]
fn closing_stale_tabs_never_restores_the_wrong_history() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sessions.json");
    let opened = json!({"id":"a","host":"host","protocol":"FTPS","port":21,"user":"one",
        "name":"before","local":"A","remote":"B","last_local":"X","last_remote":"Y"});
    let update = json!({"op":"history","path":path,"updates":[opened]});
    request(update.clone()).unwrap();
    assert!(!path.exists());
    for (field, new, local, remote) in [
        ("host", json!("new"), "left", "right"),
        ("user", json!("two"), "left", "right"),
        ("port", json!(2222), "left", "right"),
        ("tls_mode", json!("implicit"), "left", "right"),
        ("protocol", json!("FTP"), "left", "right"),
        ("id", json!("renamed"), "left", "right"),
        ("remember_folders", json!(false), "left", "right"),
        ("name", json!("new"), "X", "Y"),
        ("local", json!("other"), "left", "Y"),
        ("remote", json!("other"), "X", "right"),
    ] {
        let mut current = opened.clone();
        current["last_local"] = "left".into();
        current["last_remote"] = "right".into();
        current[field] = new.clone();
        fs::write(&path, json!({"sessions":[current]}).to_string()).unwrap();
        request(update.clone()).unwrap();
        let data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let saved = &data["sessions"][0];
        assert_eq!(saved[field], new, "{field}");
        assert_eq!(saved["last_local"], local, "{field}");
        assert_eq!(saved["last_remote"], remote, "{field}");
    }
}

#[test]
fn invalid_or_duplicate_profiles_are_preserved() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("sessions.json");
    for broken in [
        "{",
        "[]",
        r#"{"sessions":[{"id":"a"},{"id":"a"}]}"#,
        r#"{"sessions":[{"id":"a","max_channels":33}]}"#,
        r#"{"sessions":[{"id":"a","protocol":"invalid"}]}"#,
        r#"{"sessions":[{"id":"a","timeout":601}]}"#,
    ] {
        fs::write(&path, broken).unwrap();
        assert!(request(json!({"op":"check","path":path})).is_err());
        assert!(request(json!({"op":"history","path":path,"updates":[]})).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), broken);
    }
}

#[test]
fn settings_round_trip_all_sections_and_defaults() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("settings.json");
    let mut settings = request(json!({"op":"load","path":path})).unwrap();
    for (key, value) in [
        ("show_hidden", json!(true)),
        ("natural_sort", json!(true)),
        ("swap_panels", json!(true)),
        ("size_in_bytes", json!(true)),
        ("double_click", json!("view")),
        ("editor", json!("edit \"{file}\"")),
        ("auto_upload", json!(false)),
        ("retention_days", json!(0)),
        ("font_size", json!(14)),
        ("tab_width", json!(3)),
        ("wrap_text", json!(true)),
        ("fit_image", json!(false)),
        ("proxy", json!("SOCKS4")),
        ("proxy_host", json!("localhost")),
    ] {
        settings[key] = value;
    }
    settings["defaults"]["protocol"] = "SCP".into();
    settings["defaults"]["remember_folders"] = false.into();
    settings["defaults"]["auth"] = "key".into();
    settings["defaults"]["key"] = "~/.ssh/id_test".into();
    request(json!({"op":"save","path":path,"settings":settings})).unwrap();
    assert_eq!(request(json!({"op":"load","path":path})).unwrap(), settings);
}

#[test]
fn changing_authentication_drops_unused_secrets() {
    for kind in ["", "SOCKS4", "SOCKS5", "HTTP"] {
        let mut prefs:Preferences=serde_json::from_value(json!({"defaults":{"auth":"agent","key":"stale","use_config":false},
           "proxy":kind,"proxy_host":" localhost ","proxy_user":" user ","proxy_remember":true,"proxy_password":"draft"})).unwrap();
        prefs.normalize().unwrap();
        assert!(prefs.settings.defaults.use_config);
        assert_eq!(prefs.settings.defaults.key, "");
        assert_eq!(prefs.settings.proxy_host, "localhost");
        let password = matches!(kind, "SOCKS5" | "HTTP");
        assert_eq!(prefs.settings.proxy_remember, password);
        assert_eq!(prefs.proxy_password, if password { "draft" } else { "" });
    }
}

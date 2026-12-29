use std::{fs, path::Path};

use anyhow::Result;
use serde_json::{Value, json};
use twinscp_core::{manager::Manager, storage::request};

fn read(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn settings_migrate_validate_and_preserve_extensions() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let load = || request(json!({"op":"load","path":path}));
    let save = |settings: &Value| request(json!({"op":"save","path":path,"settings":settings}));
    let defaults = load().unwrap();
    assert_eq!(defaults["defaults"]["remember_folders"], true);
    assert_eq!(defaults["tab_width"], 8);
    assert!(!path.exists());
    fs::write(&path,"\u{feff}{\"future\":1,\"proxy_password\":\"legacy\",\"defaults\":{\"future\":2,\"protocol\":\"FTPS\"}}").unwrap();
    let mut settings = load().unwrap();
    assert!(settings.get("proxy_password").is_none());
    settings["editor"] = "Редактор".into();
    settings["proxy_password"] = "secret".into();
    save(&settings).unwrap();
    let disk = read(&path);
    assert_eq!(disk["future"], 1);
    assert_eq!(disk["defaults"]["future"], 2);
    assert!(disk.get("proxy_password").is_none());
    assert_eq!(load().unwrap()["editor"], "Редактор");
    for invalid in [
        json!({"retention_days":366}),
        json!({"fit_image":1}),
        json!({"proxy":"HTTP"}),
        json!({"defaults":{"timeout":601}}),
        json!({"defaults":{"max_channels":0}}),
        json!({"tab_width":0}),
    ] {
        assert!(save(&invalid).is_err());
        assert_eq!(read(&path), disk);
    }
    fs::write(&path, r#"{"defaults":[]}"#).unwrap();
    assert!(load().is_err());
    fs::write(&path, "{").unwrap();
    assert!(load().is_err() && save(&defaults).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "{");
}

fn host(path: &Path) -> impl FnMut(Value) -> Result<Value> + '_ {
    move |msg| {
        Ok(match msg["op"].as_str().unwrap() {
            "start" => json!(path),
            "credentials" => json!({}),
            "settings" => json!(true),
            "login" | "probe" => msg["session"].clone(),
            "prepare" | "commit" | "rollback" => Value::Null,
            _ => panic!("Unexpected event"),
        })
    }
}

#[test]
fn tree_crud_preserves_ids_and_removes_only_the_selected_subtree() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    let mut service = host(&path);
    let mut manager = Manager::default();
    let mut run = |cmd: Value| manager.execute(cmd, &mut service);
    assert_eq!(
        run(json!({"op":"start"})).unwrap()["form"]["proxy"],
        "direct"
    );
    for (folder, name) in [("", "Work"), ("", "Work2"), ("Work", "Web")] {
        run(json!({"op":"folder","folder":folder,"name":name,"rename":false})).unwrap();
    }
    let mut form = run(json!({"op":"select","id":"","folder":"Work/Web"})).unwrap()["form"].clone();
    form["host"] = " site ".into();
    form["password"] = "hidden-secret".into();
    form["remember"] = true.into();
    let saved = run(json!({"op":"save","form":form})).unwrap();
    assert!(!fs::read_to_string(&path).unwrap().contains("hidden-secret"));
    assert_eq!(saved["rows"][2]["name"], "site");
    assert_eq!(saved["rows"][2]["depth"], 2);
    let id = &saved["form"]["id"];
    assert!(run(json!({"op":"save","form":form})).is_err());
    let clone = run(json!({"op":"clone","id":id})).unwrap();
    assert_ne!(clone["form"]["id"], *id);
    assert_eq!(clone["form"]["name"], "site (2)");
    assert_eq!(clone["form"]["remember"], false);
    run(json!({"op":"folder","folder":"Work","name":"Dev","rename":true})).unwrap();
    assert_eq!(read(&path)["sessions"][0]["folder"], "Dev/Web");
    run(json!({"op":"delete","id":id,"folder":"Dev/Web"})).unwrap();
    assert_eq!(read(&path)["sessions"].as_array().unwrap().len(), 1);
    run(json!({"op":"delete","id":"","folder":"Dev"})).unwrap();
    assert_eq!(read(&path), json!({"sessions":[],"folders":["Work2"]}));
}

#[test]
fn legacy_profile_history_is_patched_per_side() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    let old = json!({"id":"abc","host":"server","key":"key_file","name":"project","last_local":"a","last_remote":"b"});
    fs::write(&path, json!({"sessions":[old]}).to_string()).unwrap();
    let mut service = host(&path);
    let mut manager = Manager::default();
    let mut run = |cmd: Value| manager.execute(cmd, &mut service).unwrap();
    run(json!({"op":"start"}));
    let mut form = run(json!({"op":"select","folder":"","id":"abc"}))["form"].clone();
    assert_eq!(form["proxy"], "");
    assert_eq!(form["auth"], "key");
    assert_eq!(form["max_channels"], 5);
    form["remote"] = "/public".into();
    form["name"] = "renamed".into();
    let changed = run(json!({"op":"save","form":form}));
    assert_eq!(changed["form"]["last_local"], "a");
    assert_eq!(changed["form"]["last_remote"], "");
    let mut tab = old;
    tab["port"] = 22.into();
    tab["last_local"] = "new".into();
    request(json!({"op":"history","updates":[tab],"path":path})).unwrap();
    let disk = read(&path);
    assert_eq!(disk["sessions"][0]["last_local"], "new");
    assert_eq!(disk["sessions"][0]["last_remote"], "");
    assert_eq!(disk["sessions"][0]["name"], "renamed");
    form["remember_folders"] = false.into();
    run(json!({"op":"save","form":form}));
    request(json!({"op":"history","updates":[tab],"path":path})).unwrap();
    assert_eq!(read(&path)["sessions"][0]["last_local"], "");
}

#[test]
fn template_probe_import_and_cancelled_secret_write() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    let settings = dir.path().join("settings.json");
    request(json!({"op":"save","path":settings,"settings":{"defaults":{"protocol":"FTPS","tls_mode":"implicit","auth":"key","key":"id"}}})).unwrap();
    let mut service = host(&path);
    let mut manager = Manager::default();
    let mut form = manager
        .execute(json!({"op":"start"}), &mut service)
        .unwrap()["form"]
        .clone();
    assert_eq!(form["port"], 990);
    form["host"] = "example.org".into();
    form["proxy_password"] = "unused".into();
    form["passphrase"] = "unused".into();
    let probe = manager
        .execute(json!({"op":"probe","form":form}), &mut service)
        .unwrap();
    assert_eq!(probe["auth"], "password");
    assert_eq!(probe["key"], "");
    assert_eq!(probe["proxy_password"], "");
    assert_eq!(probe["passphrase"], "");
    assert!(!path.exists());
    assert!(
        manager
            .execute(json!({"op":"save","form":form}), &mut |_| anyhow::bail!(
                "keyring"
            ))
            .is_err()
    );
    assert!(!path.exists());
    let ini = dir.path().join("пример.ini");
    fs::write(&ini,"[Sessions\\Group/Server]\nHostName=ok\n[Sessions\\skip]\nHostName=bad\nFSProtocol=5\nFtps=9").unwrap();
    for name in ["Server", "Server (2)"] {
        let result = manager
            .execute(
                json!({"op":"import","path":ini,"source":"","target":""}),
                &mut service,
            )
            .unwrap();
        assert_eq!(result["form"]["name"], name);
        assert_eq!(result["form"]["protocol"], "SFTP");
        assert!(result["message"].as_str().unwrap().contains("FTPS: 1"));
    }
}

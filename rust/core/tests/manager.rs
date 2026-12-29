use std::{fs, path::Path};

use anyhow::Result;
use serde_json::{Value, json};
use twinscp_core::{manager::Manager, storage::request};

#[derive(Default)]
struct Memory(std::cell::RefCell<std::collections::BTreeMap<String, String>>);

impl twinscp_core::vault::Vault for Memory {
    fn get(&self, _: &str, id: &str) -> Result<Option<String>> {
        Ok(self.0.borrow().get(id).cloned())
    }
    fn set(&self, _: &str, id: &str, value: &str) -> Result<()> {
        if value == "locked" {
            anyhow::bail!("locked")
        }
        self.0.borrow_mut().insert(id.into(), value.into());
        Ok(())
    }
    fn delete(&self, _: &str, id: &str) -> Result<()> {
        self.0.borrow_mut().remove(id);
        Ok(())
    }
}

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
            "recall" => json!({}),
            "settings" => json!(true),
            "login" | "probe" => msg["session"].clone(),
            "cache" => Value::Null,
            _ => panic!("Unexpected event"),
        })
    }
}

#[test]
fn tree_crud_preserves_ids_and_removes_only_the_selected_subtree() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    let mut service = host(&path);
    let mut manager = Manager::<Memory>::default();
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
    let mut manager = Manager::<Memory>::default();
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
    let mut manager = Manager::<Memory>::default();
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
    form["remember"] = true.into();
    form["password"] = "locked".into();
    assert!(
        manager
            .execute(json!({"op":"save","form":form}), &mut service)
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

#[test]
fn proxy_password_switch_and_rollback() {
    use twinscp_core::preferences::Preferences;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    let vault = Memory::default();
    let draft = |user: &str, password: &str, remember: bool| -> Preferences {
        serde_json::from_value(json!({
            "proxy":"HTTP", "proxy_host":" proxy.invalid ", "proxy_port":8080,
            "proxy_user":user, "proxy_password":password, "proxy_remember":remember
        }))
        .unwrap()
    };
    let original = Preferences::default();
    assert!(
        draft("", "bad", false)
            .save(&original, &path, &vault)
            .is_err()
    );
    assert!(
        draft("first", "", true)
            .save(&original, &path, &vault)
            .is_err()
    );
    assert!(
        draft("first", "locked", true)
            .save(&original, &path, &vault)
            .is_err()
    );
    assert!(!path.exists());
    draft("first", "one", true)
        .save(&original, &path, &vault)
        .unwrap();
    let (first, warning) = Preferences::load(&path, &vault).unwrap();
    assert_eq!(warning, "");
    assert_eq!(first.proxy_password, "one");
    assert_eq!(first.settings.proxy_host, "proxy.invalid");
    assert!(read(&path).get("proxy_password").is_none());
    let saved = fs::read(&path).unwrap();
    fs::write(&path, "{").unwrap();
    for account in ["first", "second"] {
        assert!(
            draft(account, "new", true)
                .save(&first, &path, &vault)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "{");
        assert_eq!(vault.0.borrow().len(), 1);
        assert!(vault.0.borrow().values().any(|v| v == "one"));
    }
    fs::write(&path, saved).unwrap();
    draft("second", "two", true)
        .save(&first, &path, &vault)
        .unwrap();
    assert_eq!(vault.0.borrow().len(), 1);
    let (second, _) = Preferences::load(&path, &vault).unwrap();
    assert_eq!(second.proxy_password, "two");
    let (_, warning) = Preferences::load(&path, &Memory::default()).unwrap();
    assert!(warning.contains("не найден"));
    let mut temporary = draft("second", "two", false);
    temporary.save(&second, &path, &vault).unwrap();
    assert_eq!(temporary.proxy_password, "two");
    assert!(vault.0.borrow().is_empty());
    assert_eq!(
        Preferences::load(&path, &vault).unwrap().0.proxy_password,
        ""
    );
}

#[test]
fn key_passphrase_in_vault_and_proxy_in_session_memory() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("sessions.json");
    let mut manager = Manager::<Memory>::default();
    let mut memory = json!({});
    let mut host = |req: Value| -> Result<Value> {
        match req["op"].as_str().unwrap() {
            "start" => Ok(json!(path)),
            "cache" => {
                memory = req["edits"].clone();
                for secrets in memory.as_object().unwrap().values() {
                    assert!(secrets.is_null() || secrets["passphrase"] == "");
                }
                Ok(Value::Null)
            }
            "recall" => Ok(memory[req["id"].as_str().unwrap()].clone()),
            _ => panic!("unexpected host event"),
        }
    };
    let mut form = manager.execute(json!({"op":"start"}), &mut host).unwrap()["form"].clone();
    for (field, value) in [
        ("host", "server"),
        ("auth", "key"),
        ("key", "id_ed25519"),
        ("passphrase", "key-secret"),
        ("password", "unused-secret"),
        ("proxy", "HTTP"),
        ("proxy_host", "proxy.invalid"),
        ("proxy_password", "proxy-secret"),
    ] {
        form[field] = value.into();
    }
    form["remember"] = true.into();
    let saved = manager
        .execute(json!({"op":"save","form":form}), &mut host)
        .unwrap();
    let id = &saved["form"]["id"];
    let result = manager
        .execute(json!({"op":"select","id":id,"folder":""}), &mut host)
        .unwrap();
    assert_eq!(result["form"]["passphrase"], "key-secret");
    assert_eq!(result["form"]["proxy_password"], "proxy-secret");
    assert_eq!(result["form"]["password"], "");
    assert!(!fs::read_to_string(&path).unwrap().contains("-secret"));
    manager
        .execute(json!({"op":"delete","id":id,"folder":""}), &mut host)
        .unwrap();
    assert!(memory[id.as_str().unwrap()].is_null());
}

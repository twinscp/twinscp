//! Drive the real supervisor through pipes from scripted child roles. The
//! parent runs outside the checkout with an empty, temporary user profile.
use serde_json::{Value, json};
use std::{
    env, fs,
    io::{self, Write},
    process::Command,
    time::Duration,
};

fn main() {
    match env::args().nth(1).as_deref() {
        Some("--test-app") => twinscp_app::run().unwrap(),
        Some("--manager") => manager(),
        Some("--workspace") => workspace(),
        Some("--transport") => transport(),
        Some("--preferences") => {
            let mut input = read();
            assert_eq!(input["proxy"], true);
            input["settings"]["swap_panels"] = true.into();
            send(&json!({"result":input["settings"]}));
        }
        Some("--dialog") => {
            let request = read();
            assert_eq!(request["dialog"], "permissions");
            assert_eq!(request["mode"], 0o644);
            send(&json!({"mode":0o600}));
        }
        _ => scenario(),
    }
}

fn scenario() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(".config/twinscp");
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("sessions.json");
    fs::write(&file,json!({"sessions":[{"id":"id","name":"site","host":"test.invalid","port":21,"protocol":"FTP","user":"test","local":"local","remote":"/"}]}).to_string()).unwrap();
    let mut child = Command::new(env::current_exe().unwrap())
        .arg("--test-app")
        .current_dir(tmp.path())
        .env("HOME", tmp.path())
        .env("USERPROFILE", tmp.path())
        .spawn()
        .unwrap();
    let start = std::time::Instant::now();
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        if start.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            panic!("supervisor did not finish");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let disk = fs::read_to_string(file).unwrap();
    assert!(!disk.contains("temporary"));
    let data: Value = serde_json::from_str(&disk).unwrap();
    assert_eq!(data["sessions"][0]["last_remote"], "/active");
    assert_eq!(data["sessions"][0]["last_local"], "local");
    assert!(dir.join("checked").exists());
}

fn read() -> Value {
    let mut frame = String::new();
    assert!(io::stdin().read_line(&mut frame).unwrap() > 0);
    let mut parts = frame.split('\t');
    let mut header: Value = serde_json::from_str(parts.next().unwrap()).unwrap();
    if let Some(rows) = parts.next() {
        header["rows"] = serde_json::from_str(rows).unwrap();
    }
    header
}

fn send(data: &Value) {
    println!("{data}");
    io::stdout().flush().unwrap();
}

fn call(data: &Value) -> Value {
    send(data);
    let mut reply = read();
    assert!(reply.get("error").is_none());
    reply["result"].take()
}

fn manager() {
    let file = call(&json!({"op":"start"}));
    assert_eq!(
        std::path::Path::new(file.as_str().unwrap()),
        env::home_dir()
            .unwrap()
            .join(".config/twinscp/sessions.json")
    );
    let mut login = json!({"name":"site","id":"id","protocol":"FTP","host":"test.invalid","port":21,
        "user":"test","password":"temporary","proxy":"direct","proxy_password":"","remote":"/","local":"local"});
    let cache = call(&json!({"op":"recall","id":"id"}));
    if cache["password"] == "temporary" {
        login["remote"] = "/other".into();
    } else {
        call(&json!({"op":"cache","edits":{"id":{"password":"temporary"}}}));
        assert_eq!(call(&json!({"op":"settings","proxy":true})), true);
        let probe = call(&json!({"op":"probe","session":login}));
        assert!(probe["message"].as_str().unwrap().contains("/home"));
    }
    call(&json!({"op":"login","session":login}));
}

fn transport() {
    let config = read();
    assert_eq!(config["proxy"], "");
    assert_eq!(config["password"], "temporary");
    let mut editor = false;
    let mut frame = String::new();
    while io::stdin().read_line(&mut frame).unwrap() > 0 {
        let req: Value = serde_json::from_str(&frame).unwrap();
        frame.clear();
        let id = &req["id"];
        let result = match req["op"].as_str().unwrap() {
            "probe" => json!("/home"),
            "list" => {
                json!([req["path"],[{"name":"файл.txt","mode":33188,"size":4,"modified":1,"hidden":false,"permissions_known":true}]])
            }
            "copy" => {
                assert_eq!(req["names"], json!(["файл.txt"]));
                send(&json!({"id":id,"progress":["файл.txt",2,4]}));
                Value::Null
            }
            "permissions" if req["mode"].is_null() => json!(0o644),
            "permissions" => req["mode"].clone(),
            "editor" => {
                editor = true;
                Value::Null
            }
            _ => panic!("unexpected command"),
        };
        send(&json!({"id":id,"result":result}));
    }
    if editor {
        send(&json!({"event":"unsent","paths":["copy.txt"]}));
    }
}

fn until(op: &str, accept: impl Fn(&Value) -> bool) -> Value {
    loop {
        let data = read();
        assert!(!data.to_string().contains("temporary"));
        if data["op"] == op && accept(&data) {
            return data;
        }
        assert_ne!(data["op"], "notice", "{data}");
    }
}

fn workspace() {
    send(&json!({"op":"ready"}));
    until("settings", |v| v["swap"] == true);
    until("listing", |v| v["remote"] == true);
    until("status", |v| v["busy"] == false);
    let mut action = json!({"op":"action","tab":1,"key":5,"revision":0,"remote":false,
        "destination":1,"selection":{"current":0,"selected":[0]}});
    send(&action);
    until("status", |v| {
        v["message"].as_str().unwrap().contains("изменился")
    });
    action["revision"] = 1.into();
    action["destination"] = 0.into();
    send(&action);
    until("status", |v| {
        v["message"].as_str().unwrap().contains("изменился")
    });
    action["destination"] = 1.into();
    send(&action);
    until("status", |v| v["percent"] == 50);
    let copied = until("listing", |v| v["remote"] == true && v["revision"] == 2);
    assert_eq!(copied["rows"][0]["name"], "файл.txt");
    action["revision"] = 2.into();
    action["remote"] = true.into();
    action["key"] = 9.into();
    send(&action);
    until("patch", |v| v["rows"]["mode"] == 0o100_600);
    action["key"] = 4.into();
    send(&action);
    send(
        &json!({"op":"navigate","kind":"address","text":"active","tab":1,"revision":2,"remote":true}),
    );
    until("listing", |v| v["path"] == "/active");
    send(&json!({"op":"manager"}));
    until("listing", |v| v["tab"] == 2 && v["path"] == "/other");
    send(&json!({"op":"exit","order":[2,1]}));
    let notice = until("notice", |_| true);
    assert!(notice["message"].as_str().unwrap().contains("copy.txt"));
    until("bye", |_| true);
    fs::write(".config/twinscp/checked", b"").unwrap();
}

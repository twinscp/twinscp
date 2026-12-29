//! Optional end-to-end checks for the project's ephemeral Compose services.
use super::{Worker, editor, proxy::Proxy, worker::session};
use serde_json::{Value, json};
use std::{fs, path::Path, process::Command};

const MATRIX: [(&str, u16); 5] = [
    ("SFTP", 2222),
    ("SCP", 2222),
    ("FTP", 2121),
    ("FTPS", 2121),
    ("FTPS", 2990),
];

fn from_container(service: &str, path: &str) -> Vec<u8> {
    let out = Command::new("docker")
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .args(["compose", "exec", "-T", service, "cat", path])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "Start the TwinSCP Compose services first"
    );
    out.stdout
}

fn config(root: &Path, protocol: &str, port: u16) -> Value {
    let mut s = session(protocol, port);
    if port == 2222 {
        let public = String::from_utf8(from_container("ssh", "/keys/host.pub")).unwrap();
        s["trusted"] = json!([public.split_whitespace().nth(1).unwrap()]);
    }
    if protocol == "FTPS" {
        let ca = root.join("server.pem");
        fs::write(&ca, from_container("ftp", "/tls/server.pem")).unwrap();
        s["ca_file"] = json!(ca);
        if port == 2990 {
            s["tls_mode"] = "implicit".into();
        }
    }
    s
}

fn name(root: &Path) -> String {
    format!(
        "Тест ' $x ; {}",
        root.file_name().unwrap().to_string_lossy()
    )
}

fn roundtrip(root: &Path, w: &mut Worker) {
    let home = w.call(json!({"op":"probe"})).as_str().unwrap().to_owned();
    let folder = name(root);
    let remote = format!("{}/{folder}", home.trim_end_matches('/'));
    let src = root.join("source");
    let dst = root.join("download");
    let source = src.join(&folder);
    let result = dst.join(&folder);
    let payload: Vec<_> = (0..=255_u8).cycle().take(1024 * 1024).collect();
    fs::create_dir_all(source.join("nested")).unwrap();
    fs::create_dir(&dst).unwrap();
    fs::write(source.join("nested/data.bin"), &payload[..262_144]).unwrap();
    fs::write(source.join("test.bin"), &payload).unwrap();
    fs::write(source.join("empty"), []).unwrap();
    fs::write(source.join("правка.txt"), "before").unwrap();
    let upload = json!({"op":"copy","remote":false,"src":src,"dst":home,"names":[folder]});
    let id = w.send(upload.clone());
    let first = w.wait_for(|v| v["id"] == id);
    assert!(first["progress"].is_array(), "{first}");
    assert_eq!(w.list(&home)[0], home);
    let done = w.wait_for(|v| v["id"] == id && v.get("progress").is_none());
    assert!(done.get("result").is_some(), "{done}");
    let listing = w.list(&remote);
    assert_eq!(listing[1].as_array().unwrap().len(), 4);
    assert!(w.reply(upload)["error"].is_string());
    w.mutate(&remote, 7, &[], "new");
    w.mutate(&remote, 6, &["empty"], "renamed");
    w.mutate(&remote, 6, &["test.bin", "renamed"], "new");
    let path = format!("{remote}/правка.txt");
    let read = json!({"op":"permissions","path":path});
    assert!(w.call(read.clone()).is_number());
    assert_eq!(
        w.call(json!({"op":"permissions","path":path,"mode":0o640})),
        0o640
    );
    let preview = w.call(json!({"op":"preview","remote":true,"path":path}));
    let snapshot = Path::new(preview["local"].as_str().unwrap());
    assert_eq!(fs::read(snapshot).unwrap(), b"before");
    w.call(json!({"op":"release","token":preview["token"]}));
    assert!(!snapshot.exists());
    let local = editor::open(w, root, &path, true, true, 0);
    editor::replace(&local, b"updated");
    assert_eq!(w.event("uploaded")["attrs"]["size"], 7);
    assert_eq!(w.call(read), 0o640);
    w.call(json!({"op":"copy","remote":true,"src":home,"dst":dst,"names":[folder]}));
    assert!(fs::read(result.join("new/test.bin")).unwrap() == payload);
    assert_eq!(fs::read(result.join("new/renamed")).unwrap(), b"");
    assert!(fs::read(result.join("nested/data.bin")).unwrap() == payload[..262_144]);
    assert_eq!(fs::read(result.join("правка.txt")).unwrap(), b"updated");
    w.mutate(&home, 8, &[&folder], "");
    assert!(
        !w.list(&home)[1]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == folder)
    );
    w.close();
    assert!(!local.exists());
}

#[test]
#[ignore = "requires the TwinSCP Compose services"]
fn all_protocols() {
    for (protocol, port) in MATRIX {
        eprintln!("{protocol} {port}");
        let tmp = tempfile::tempdir().unwrap();
        let s = config(tmp.path(), protocol, port);
        let mut w = Worker::new(tmp.path(), &s);
        roundtrip(tmp.path(), &mut w);
    }
}

#[test]
#[ignore = "requires the TwinSCP Compose services"]
fn all_proxy_routes() {
    for (protocol, port) in MATRIX {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = config(tmp.path(), protocol, port);
        for kind in ["HTTP", "SOCKS4", "SOCKS5"] {
            eprintln!("{protocol} {port} via {kind}");
            let proxy = Proxy::start(kind, &mut s);
            let mut w = Worker::new(tmp.path(), &s);
            let home = w.call(json!({"op":"probe"}));
            let folder = name(tmp.path());
            let file = tmp.path().join(&folder);
            fs::write(&file, b"proxied").unwrap();
            w.call(
                json!({"op":"copy","remote":false,"src":tmp.path(),"dst":home,"names":[folder]}),
            );
            fs::remove_file(&file).unwrap();
            w.call(json!({"op":"copy","remote":true,"src":home,"dst":tmp.path(),"names":[folder]}));
            assert_eq!(fs::read(file).unwrap(), b"proxied");
            w.mutate(home.as_str().unwrap(), 8, &[&folder], "");
            w.close();
            let ports = proxy.ports.lock().unwrap();
            assert_eq!(ports[0], port);
            if port == 2222 {
                assert_eq!(ports.len(), 1);
            } else {
                assert!(ports.iter().filter(|p| **p >= 30000).count() >= 2);
            }
        }
    }
}

#[test]
#[ignore = "requires the TwinSCP Compose services"]
fn ssh_trust_and_ftps_certificate() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let probe = json!({"op":"probe"});
    let mut ssh = session("SFTP", 2222);
    assert!(Worker::new(root, &ssh).reply(probe.clone())["error"].is_string());
    ssh["strict"] = false.into();
    let first = Worker::new(root, &ssh).reply(probe.clone());
    let key = first["unknown"]
        .as_str()
        .unwrap()
        .split_whitespace()
        .nth(1)
        .unwrap();
    assert_eq!(config(root, "SFTP", 2222)["trusted"][0], key);
    ssh["trusted"] = json!(["mismatch"]);
    let bad = Worker::new(root, &ssh).reply(probe.clone());
    assert!(bad["error"].is_string() && bad.get("unknown").is_none());
    for port in [2121, 2990] {
        let mut s = config(root, "FTPS", port);
        let pem = s["ca_file"].take();
        s["ca_file"] = "".into();
        let bad = Worker::new(root, &s).reply(probe.clone());
        assert!(bad["error"].as_str().unwrap().contains("FTPS"));
        s["ca_file"] = pem;
        assert!(Worker::new(root, &s).call(probe.clone()).is_string());
        // Resolve a deliberately wrong name to the same loopback TLS endpoint.
        s["host"] = "wrong.invalid".into();
        let _proxy = Proxy::start("HTTP", &mut s);
        let result = Worker::new(root, &s).reply(probe.clone());
        assert!(result["error"].as_str().unwrap().contains("FTPS"));
    }
}

#[test]
#[ignore = "requires the TwinSCP Compose services"]
fn ssh_reconnect_after_disconnect() {
    let tmp = tempfile::tempdir().unwrap();
    let mut s = config(tmp.path(), "SFTP", 2222);
    let proxy = Proxy::start("SOCKS5", &mut s);
    let mut w = Worker::new(tmp.path(), &s);
    let home = w.call(json!({"op":"probe"}));
    proxy.disconnect_ssh();
    // Let the SSH reader observe EOF before the next user action.
    std::thread::sleep(std::time::Duration::from_millis(250));
    assert_eq!(w.list(".")[0], home);
    w.close();
    assert_eq!(*proxy.ports.lock().unwrap(), [2222, 2222]);
}

#[test]
#[ignore = "requires the TwinSCP Compose services"]
fn encrypted_identity_and_single_channel() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let key = root.join("key with spaces");
    fs::write(&key, from_container("ssh", "/keys/test-user")).unwrap();
    let mut s = config(root, "SFTP", 2222);
    s["auth"] = "key".into();
    s["password"] = "".into();
    s["identities"] = json!([key]);
    s["passphrase"] = "fixture".into();
    s["max_channels"] = 1.into();
    let mut w = Worker::new(root, &s);
    assert!(w.call(json!({"op":"probe"})).is_string());
    let name = name(root);
    fs::write(root.join(&name), b"single").unwrap();
    let id = w.send(json!({"op":"copy","remote":false,"src":root,"dst":".","names":[name]}));
    let done = w.wait_for(|v| v["id"] == id && v.get("progress").is_none());
    assert!(done.get("result").is_some(), "{done}");
    assert!(
        w.list(".")[1]
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["name"] == name)
    );
    w.mutate(".", 8, &[&name], "");
    w.close();
}

use super::{Worker, ftp::Site};
use serde_json::json;
use std::{
    fs,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

const REMOTE: &str = "/test file.txt";

// The editor runs in another process, with no GUI dependencies. libtest accepts
// several exact filters. The absolute file path cannot match another test.
pub fn open(
    w: &mut Worker,
    home: &Path,
    path: &str,
    remote: bool,
    auto: bool,
    days: u16,
) -> PathBuf {
    let report = home.join("opened");
    let exe = std::env::current_exe().unwrap();
    let editor = format!(
        r#""{}" --exact editor::external_editor "{{file}}""#,
        exe.display()
    );
    w.call(
        json!({"op":"editor","action":{"kind":"open","remote":remote,"path":path,
        "settings":{"editor":editor,"auto_upload":auto,"retention_days":days}}}),
    );
    let start = Instant::now();
    loop {
        if let Ok(name) = fs::read_to_string(&report)
            && !name.is_empty()
        {
            fs::remove_file(report).unwrap();
            return PathBuf::from(name);
        }
        assert!(
            start.elapsed() < Duration::from_secs(15),
            "editor did not open {path}"
        );
        thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn external_editor() {
    // When run normally, check F4 for a local file with spaces. When launched
    // by the worker, acknowledge the exact path handed to the external editor.
    let args: Vec<_> = std::env::args_os().collect();
    if let [_, flag, test, path] = args.as_slice()
        && flag == "--exact"
        && test == "editor::external_editor"
        && Path::new(path).is_absolute()
        && std::env::var_os("TWINSCP_EDITOR_FIXTURE").is_some()
    {
        assert!(Path::new(path).is_file());
        fs::write("opening", path.to_str().unwrap()).unwrap();
        fs::rename("opening", "opened").unwrap();
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut w = Worker::new(tmp.path(), &site.config());
    let file = tmp.path().join("файл #1.txt");
    fs::write(&file, "local").unwrap();
    assert_eq!(
        open(&mut w, tmp.path(), file.to_str().unwrap(), false, true, 0),
        file
    );
    w.close();
    assert_eq!(fs::read(&file).unwrap(), b"local");
    assert_eq!(site.state().commands, Vec::<String>::new());
}

pub fn replace(file: &Path, bytes: &[u8]) {
    let other = file.with_extension("tmp");
    fs::write(&other, bytes).unwrap();
    fs::rename(other, file).unwrap();
}

#[test]
fn reopen_atomic_save_and_final_pass() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut w = Worker::new(tmp.path(), &site.config());
    let file = open(&mut w, tmp.path(), REMOTE, true, true, 0);
    assert_eq!(fs::read(&file).unwrap(), b"before");
    assert_eq!(open(&mut w, tmp.path(), REMOTE, true, true, 0), file);
    assert_eq!(
        site.state()
            .commands
            .iter()
            .filter(|c| *c == "RETR")
            .count(),
        1
    );
    replace(&file, b"updated");
    let event = w.event("uploaded");
    assert_eq!(event["path"], REMOTE);
    assert_eq!(event["attrs"]["size"], 7);
    let time = file.metadata().unwrap().modified().unwrap();
    fs::write(&file, "another").unwrap();
    fs::File::options()
        .write(true)
        .open(&file)
        .unwrap()
        .set_modified(time)
        .unwrap();
    w.close();
    assert_eq!(site.state().writes, [b"updated", b"another"]);
    assert!(!file.exists());
}

#[test]
fn save_during_upload_uses_stable_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut w = Worker::new(tmp.path(), &site.config());
    let file = open(&mut w, tmp.path(), REMOTE, true, true, 0);
    let (start, resume) = site.pause_upload();
    let first = vec![42; 4 * 1024 * 1024];
    fs::write(&file, &first).unwrap();
    start.recv_timeout(Duration::from_secs(15)).unwrap();
    fs::write(&file, "second").unwrap();
    // Listing on a second channel must complete while the write is blocked.
    assert_eq!(w.list("/")[1][0]["name"], "test file.txt");
    resume.send(()).unwrap();
    w.event("uploaded");
    w.event("uploaded");
    w.close();
    let state = site.state();
    assert_eq!(state.writes.len(), 2);
    assert!(state.writes[0] == first);
    assert_eq!(state.data, b"second");
}

#[test]
fn manual_flush_and_mixed_retention() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut w = Worker::new(tmp.path(), &site.config());
    let sent = open(&mut w, tmp.path(), REMOTE, true, false, 0);
    fs::write(&sent, "manual").unwrap();
    assert_eq!(w.event("unsent")["paths"], json!([sent]));
    assert_eq!(site.state().writes, Vec::<Vec<u8>>::new());
    w.call(json!({"op":"editor","action":{"kind":"flush"}}));
    w.event("uploaded");
    let pending = open(&mut w, tmp.path(), "/other.txt", true, false, 0);
    replace(&pending, b"unsent");
    w.close();
    assert_eq!(site.state().data, b"manual");
    assert!(!sent.exists());
    assert_eq!(fs::read(&pending).unwrap(), b"unsent");
    assert!(
        !pending
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join(".synced")
            .exists()
    );
}

#[test]
fn failed_upload_survives_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut w = Worker::new(tmp.path(), &site.config());
    let file = open(&mut w, tmp.path(), REMOTE, true, true, 0);
    site.state().refuse = true;
    fs::write(&file, "not sent").unwrap();
    let error = w.event("error");
    assert!(
        error["message"]
            .as_str()
            .unwrap()
            .contains(file.to_str().unwrap())
    );
    w.close();
    assert_eq!(fs::read(file).unwrap(), b"not sent");
    assert_eq!(site.state().writes, Vec::<Vec<u8>>::new());
}

#[test]
fn independent_tabs_and_live_settings() {
    let one = tempfile::tempdir().unwrap();
    let two = tempfile::tempdir().unwrap();
    let site = Site::new();
    let mut a = Worker::new(one.path(), &site.config());
    let mut b = Worker::new(two.path(), &site.config());
    let local = open(&mut a, one.path(), REMOTE, true, true, 1);
    let other = open(&mut b, two.path(), REMOTE, true, true, 0);
    assert_ne!(other, local);
    a.call(json!({"op":"editor","action":{"kind":"configure",
        "settings":{"auto_upload":false,"editor":"","retention_days":1}}}));
    fs::write(&local, "unsent").unwrap();
    a.event("unsent");
    fs::write(&other, "second tab").unwrap();
    b.event("uploaded");
    b.close();
    a.close();
    assert_eq!(site.state().writes, [b"second tab"]);
    assert_eq!(fs::read(local).unwrap(), b"unsent");
    assert!(!other.exists());
}

/// A real Save in the VS Code extension host followed by fifty atomic saves.
/// The extension only gets an acknowledgement after the FTP server receives
/// the expected contents. The client never sees the acknowledgement file.
#[test]
#[ignore = "requires VS Code (code on PATH) and a graphical session"]
fn vscode_saves() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let site = Site::new();
    site.state().data = b"original".to_vec();
    let mut w = Worker::new(root, &site.config());
    let local = open(&mut w, root, REMOTE, true, true, 0);
    let extension = root.join("extension");
    fs::create_dir(&extension).unwrap();
    let ack = root.join("received");
    fs::write(&ack, "original").unwrap();
    fs::write(
        extension.join("paths.json"),
        json!({"local":local,"remote":ack}).to_string(),
    )
    .unwrap();
    fs::write(
        extension.join("package.json"),
        json!({"name":"twinscp-save-test","publisher":"local",
            "version":"0.0.1","engines":{"vscode":"^1.85.0"},"main":"./runner.js"})
        .to_string(),
    )
    .unwrap();
    fs::write(extension.join("runner.js"), include_str!("save.js")).unwrap();
    let command = format!(
        r#"code --new-window --disable-extensions --disable-updates --skip-welcome --skip-release-notes --disable-telemetry --user-data-dir="{}" --extensions-dir="{}" --extensionDevelopmentPath="{}" --extensionTestsPath="{}" "{{file}}""#,
        root.join("profile").display(),
        root.join("addons").display(),
        extension.display(),
        extension.join("runner.js").display()
    );
    w.call(
        json!({"op":"editor","action":{"kind":"open","remote":true,"path":REMOTE,
        "settings":{"editor":command,"auto_upload":true,"retention_days":0}}}),
    );
    let report = extension.join("report.json");
    let start = Instant::now();
    loop {
        if let Ok(result) = fs::read(&report)
            && let Ok(result) = serde_json::from_slice::<serde_json::Value>(&result)
        {
            assert_eq!(result["atomic"], 50, "{result}");
            break;
        }
        let bytes = site.state().data.clone();
        if fs::read(&ack).unwrap() != bytes {
            replace(&ack, &bytes);
        }
        assert!(
            start.elapsed() < Duration::from_secs(100),
            "VS Code did not report"
        );
        thread::sleep(Duration::from_millis(25));
    }
    w.close();
    assert_eq!(site.state().writes.len(), 51);
    assert_eq!(site.state().data, b"revision-50");
    // Give the separate extension host time to release the temporary profile.
    thread::sleep(Duration::from_secs(2));
}

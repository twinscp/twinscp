//! Native application supervisor. Each tab owns an independent queue and
//! transport. No Qt objects or shell commands cross this boundary.
#![forbid(unsafe_code)]
mod ipc;
mod pane;
mod ssh;
mod tab;

use anyhow::{Context, Result, bail, ensure};
use ipc::{Process, Window, dialog, message, read_line};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    env,
    path::PathBuf,
    sync::mpsc::{self, Sender},
    thread,
    time::Duration,
};
use twinscp_core::{
    preferences::Preferences,
    storage::{self, Session},
};
use twinscp_vault::System;

enum Event {
    Request(Value),
    Disconnected,
    Ask(i32, Value, Sender<Result<Value>>),
    Listed(i32, bool, String),
    Retired(i32),
}

struct Handle {
    profile: Session,
    input: Sender<tab::Input>,
}

struct App {
    home: PathBuf,
    profiles: PathBuf,
    prefs: Preferences,
    memory: HashMap<String, Value>,
    tabs: HashMap<i32, Handle>,
    workers: HashMap<i32, thread::JoinHandle<()>>,
    serial: i32,
    events: Sender<Event>,
    window: Window,
    exiting: bool,
    disconnected: bool,
}

fn editor(s: &storage::Settings) -> Value {
    json!({"editor":s.editor,"auto_upload":s.auto_upload,"retention_days":s.retention_days})
}

fn same(a: &Session, b: &Session) -> bool {
    let (x, y) = (&a.connection, &b.connection);
    a.id == b.id
        && a.host == b.host
        && x.protocol == y.protocol
        && x.port == y.port
        && x.user == y.user
        && (x.protocol != "FTPS" || x.tls_mode == y.tls_mode)
}

impl App {
    fn publish(&self) {
        let s = &self.prefs.settings;
        self.window.send(
            &json!({"op":"settings","hidden":s.show_hidden,"natural":s.natural_sort,
            "foldersByName":s.folders_by_name,"bytes":s.size_in_bytes,"swap":s.swap_panels,
            "view":s.double_click=="view","wrapText":s.wrap_text,"fontSize":s.font_size,
            "tabWidth":s.tab_width,"fitImage":s.fit_image,"retentionDays":s.retention_days}),
        );
        for tab in self.tabs.values() {
            let _ = tab.input.send(tab::Input::Settings(editor(s)));
        }
    }

    fn settings(&mut self, proxy: bool) -> Result<bool> {
        let mut reply = dialog(
            "--preferences",
            &json!({"path":self.profiles.with_file_name("settings.json"),
            "settings":self.prefs,"proxy":proxy}),
        )?;
        let data = reply["result"].take();
        if data.is_null() {
            return Ok(false);
        }
        self.prefs = serde_json::from_value(data)?;
        self.publish();
        Ok(true)
    }

    fn manager(&mut self) -> Result<()> {
        let mut proc = Process::spawn("--manager")?;
        let mut reader = proc.output()?;
        let mut login = None;
        while let Some(mut req) = read_line(&mut reader)? {
            let result = match req["op"].as_str() {
                Some("start") => Ok(json!(self.profiles)),
                Some("settings") => self.settings(req["proxy"] == true).map(Value::Bool),
                Some("recall") => Ok(self
                    .memory
                    .get(req["id"].as_str().unwrap_or_default())
                    .cloned()
                    .unwrap_or_else(|| json!({}))),
                Some("cache") => {
                    if let Some(edits) = req["edits"].as_object_mut() {
                        for (id, secrets) in edits {
                            if secrets.is_null() {
                                self.memory.remove(id);
                            } else {
                                self.memory.insert(id.clone(), secrets.take());
                            }
                        }
                    }
                    Ok(Value::Null)
                }
                Some("probe") => self.probe(&mut proc, req["session"].take()),
                Some("login") => {
                    login = Some(req["session"].take());
                    Ok(Value::Null)
                }
                _ => Err(anyhow::anyhow!("Неизвестный запрос менеджера.")),
            };
            let reply = match result {
                Ok(data) => json!({"result":data}),
                Err(e) => json!({"error":format!("{e:#}")}),
            };
            if proc.child.try_wait()?.is_some() {
                break;
            }
            proc.send(&reply)?;
        }
        proc.finish()?;
        if let Some(data) = login {
            self.open(data)?;
        }
        Ok(())
    }

    fn probe(&self, manager: &mut Process, login: Value) -> Result<Value> {
        let mut route = ssh::Route::new(login, &self.prefs, &self.home)?;
        loop {
            let mut probe = Process::spawn("--transport")?;
            probe.send(route.config()?)?;
            probe.send(&json!({"id":1,"op":"probe"}))?;
            let mut out = probe.output()?;
            // Closing the manager cancels a read-only probe, never a tab write.
            let reader = thread::Builder::new()
                .name("probe".into())
                .spawn(move || read_line(&mut out))?;
            while !reader.is_finished() {
                if manager.child.try_wait()?.is_some() {
                    let _ = probe.child.kill();
                    let _ = reader.join();
                    return Ok(json!({}));
                }
                thread::sleep(Duration::from_millis(30));
            }
            let response = reader
                .join()
                .map_err(|_| anyhow::anyhow!("Ошибка проверки подключения."))??
                .context("Потеряно соединение с файловым процессом.")?;
            probe.finish()?;
            if let Some(key) = response["unknown"].as_str() {
                if manager.child.try_wait()?.is_some()
                    || !route.confirm(key, |req| dialog("--dialog", &req))?
                {
                    return Ok(json!({}));
                }
                continue;
            }
            if let Some(error) = response["error"].as_str() {
                bail!("{error}");
            }
            let directory = response["result"]
                .as_str()
                .context("Нет домашнего каталога.")?;
            return Ok(
                json!({"message":format!("Подключение установлено. Домашний каталог — {directory}")}),
            );
        }
    }

    fn open(&mut self, data: Value) -> Result<()> {
        let mut profile: Session = serde_json::from_value(data.clone())?;
        let route = ssh::Route::new(data, &self.prefs, &self.home)?;
        self.serial = self
            .serial
            .checked_add(1)
            .context("Слишком много вкладок.")?;
        let id = self.serial;
        let (input, worker) = tab::start(
            id,
            profile.clone(),
            route,
            editor(&self.prefs.settings),
            self.events.clone(),
            self.window.clone(),
        )?;
        // Only confirmed listings may be written back, never an old hint.
        profile.last_local.clear();
        profile.last_remote.clear();
        self.workers.insert(id, worker);
        self.tabs.insert(id, Handle { profile, input });
        Ok(())
    }

    fn retire(&mut self, id: i32) -> Option<Session> {
        let tab = self.tabs.remove(&id)?;
        let _ = tab.input.send(tab::Input::Close);
        let save = tab.profile.connection.remember_folders
            && (!tab.profile.last_local.is_empty() || !tab.profile.last_remote.is_empty())
            && !self
                .tabs
                .values()
                .any(|other| same(&tab.profile, &other.profile));
        save.then_some(tab.profile)
    }

    fn history(&self, updates: &[Session]) {
        if !updates.is_empty()
            && let Err(e) =
                storage::request(json!({"op":"history", "path":self.profiles, "updates":updates}))
        {
            self.window
                .notice("Не удалось запомнить каталоги", &format!("{e:#}"));
        }
    }

    fn shutdown(&mut self, order: Option<&Vec<Value>>) {
        self.exiting = true;
        let mut ids: Vec<_> = order.into_iter().flatten().filter_map(number).collect();
        ids.extend(self.tabs.keys().copied());
        // Retire the active tab last. An earlier close may still be flushing
        // uploads, so never let worker completion order decide folder history.
        let updates: Vec<_> = ids.into_iter().filter_map(|id| self.retire(id)).collect();
        self.history(&updates);
    }

    fn modal(&mut self, op: &str) {
        self.window.send(&json!({"op":"modal","blocked":true}));
        let result = if op == "settings" {
            self.settings(false).map(|_| ())
        } else {
            self.manager()
        };
        if let Err(e) = result {
            self.window.notice("TwinSCP", &format!("{e:#}"));
        }
        self.window.send(&json!({"op":"modal","blocked":false}));
        if op != "settings" && self.tabs.is_empty() {
            self.shutdown(None);
        }
    }

    fn request(&mut self, req: Value) {
        if self.exiting {
            return;
        }
        let id = number(&req["tab"]).unwrap_or_default();
        match req["op"].as_str() {
            Some("ready") => {
                self.publish();
                self.modal("manager");
            }
            Some(op @ ("manager" | "settings")) => self.modal(op),
            Some("exit") => self.shutdown(req["order"].as_array()),
            Some("close") => {
                if let Some(update) = self.retire(id) {
                    self.history(&[update]);
                }
            }
            Some("action" | "navigate" | "upload" | "release") => {
                if let Some(tab) = self.tabs.get(&id) {
                    let _ = tab.input.send(tab::Input::Request(req));
                }
            }
            _ => (),
        }
    }

    fn dispatch(&mut self, event: Event) {
        match event {
            Event::Request(req) => self.request(req),
            Event::Disconnected => {
                self.disconnected = true;
                self.shutdown(None);
            }
            Event::Ask(id, req, reply) => {
                if !self.tabs.contains_key(&id) {
                    return;
                }
                self.window.send(&json!({"op":"modal","blocked":true}));
                let result = dialog("--dialog", &req);
                self.window.send(&json!({"op":"modal","blocked":false}));
                let _ = reply.send(result);
            }
            Event::Listed(id, remote, folder) => {
                if let Some(tab) = self.tabs.get_mut(&id) {
                    if remote {
                        tab.profile.last_remote = folder;
                    } else {
                        tab.profile.last_local = folder;
                    }
                }
            }
            Event::Retired(id) => {
                self.tabs.remove(&id);
                if let Some(handle) = self.workers.remove(&id)
                    && handle.join().is_err()
                {
                    self.window
                        .notice("TwinSCP", "Неожиданное завершение потока вкладки.");
                }
            }
        }
    }
}

fn number(value: &Value) -> Option<i32> {
    value.as_i64().and_then(|v| i32::try_from(v).ok())
}

/// Start the desktop from any working directory, using the current executable
/// for all Qt windows and transfer workers.
///
/// # Errors
/// Returns an error on invalid startup files or an unexpected workspace exit.
pub fn run() -> Result<()> {
    let result = launch();
    if let Err(e) = &result {
        let _ = message("TwinSCP", &format!("{e:#}"), false);
    }
    result
}

fn launch() -> Result<()> {
    let home = env::home_dir().context("Нет домашнего каталога.")?;
    let profiles = home.join(".config/twinscp/sessions.json");
    storage::request(json!({"op":"check","path":profiles}))
        .context("Ошибка чтения sessions.json")?;
    let (prefs, warning) = Preferences::load(&profiles.with_file_name("settings.json"), &System)
        .context("Ошибка чтения settings.json")?;
    if !warning.is_empty() {
        message("Прокси", &warning, false)?;
    }
    let mut proc = Process::spawn("--workspace")?;
    let (events, rx) = mpsc::channel();
    let mut input = proc.output()?;
    let sender = events.clone();
    let mut app = App {
        home,
        profiles,
        prefs,
        events,
        window: Window::new(proc.input()?),
        serial: 0,
        tabs: HashMap::new(),
        workers: HashMap::new(),
        memory: HashMap::new(),
        exiting: false,
        disconnected: false,
    };
    let reader = thread::Builder::new()
        .name("workspace".into())
        .spawn(move || {
            while let Ok(Some(value)) = read_line(&mut input) {
                if sender.send(Event::Request(value)).is_err() {
                    return;
                }
            }
            let _ = sender.send(Event::Disconnected);
        })?;
    loop {
        app.dispatch(rx.recv()?);
        if app.exiting && app.workers.is_empty() {
            break;
        }
    }
    let lost = app.disconnected;
    app.window.send(&json!({"op":"bye"}));
    if lost {
        drop(app);
    }
    let status = proc.finish();
    let _ = reader.join();
    status?;
    ensure!(!lost, "Потеряно соединение с главным окном TwinSCP.");
    Ok(())
}

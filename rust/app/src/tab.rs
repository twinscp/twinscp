//! Serial navigation and mutation queue per tab, with concurrent transfers
//! and editor events. Only the tab thread mutates its snapshots and job IDs.
use super::{
    Event,
    ipc::{self, Process, Window},
    pane::Pane,
    ssh::Route,
};
use anyhow::{Context, Result, bail, ensure};
use chrono::Local;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    process::ChildStdin,
    sync::mpsc::{self, Sender},
    thread,
};
use twinscp_core::{commander::format_size, storage::Session};

pub enum Input {
    Request(Value),
    Settings(Value),
    Close,
    Reply(u64, Value),
    Stopped(u64, bool),
}

struct Worker {
    pipe: Option<ChildStdin>,
    reader: Option<thread::JoinHandle<()>>,
}

impl Worker {
    fn start(config: &Value, tx: Sender<Input>, generation: u64) -> Result<Self> {
        let mut proc = Process::spawn("--transport")?;
        proc.send(config)?;
        let mut out = proc.output()?;
        let pipe = proc.input()?;
        let reader = thread::Builder::new()
            .name("transport".into())
            .spawn(move || {
                let complete = loop {
                    match ipc::read_line(&mut out) {
                        Ok(Some(data)) => {
                            if tx.send(Input::Reply(generation, data)).is_err() {
                                break false;
                            }
                        }
                        Ok(None) => break true,
                        Err(_) => {
                            let _ = proc.child.kill();
                            break false;
                        }
                    }
                };
                drop(out);
                let clean = proc.finish().is_ok() && complete;
                let _ = tx.send(Input::Stopped(generation, clean));
            })?;
        Ok(Self {
            pipe: Some(pipe),
            reader: Some(reader),
        })
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        self.pipe.take();
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

struct CopyJob {
    id: u64,
    destination: bool,
    folder: String,
    message: String,
    percent: u64,
}

struct Job {
    request: Value,
    title: &'static str,
}

impl Job {
    fn list(remote: bool, path: &str, previous: &str) -> Self {
        Self {
            request: json!({"op":"list","remote":remote,"path":path,"previous":previous}),
            title: "Чтение каталога…",
        }
    }
    fn listing(&self, remote: bool) -> bool {
        self.request["op"] == "list" && self.request["remote"] == remote
    }
}

struct Tab {
    id: i32,
    ui: Window,
    events: Sender<Event>,
    input: Sender<Input>,
    route: Route,
    panes: [Pane; 2],
    generation: u64,
    worker: Option<Worker>,
    serial: u64,
    current: Option<(u64, Job)>,
    pending: VecDeque<Job>,
    copy: Option<CopyJob>,
    editor: Value,
    editing: bool,
    message: String,
    unsent: Vec<String>,
}

fn ask(tx: &Sender<Event>, id: i32, request: Value) -> Result<Value> {
    let (respond, rx) = mpsc::channel();
    tx.send(Event::Ask(id, request, respond))
        .map_err(|_| anyhow::anyhow!("Окно закрыто"))?;
    rx.recv().context("Окно закрыто")?
}

// A failed tab thread must not leave the supervisor waiting for it forever.
struct Completion(i32, Sender<Event>);
impl Drop for Completion {
    fn drop(&mut self) {
        let _ = self.1.send(Event::Retired(self.0));
    }
}

pub fn start(
    id: i32,
    profile: Session,
    route: Route,
    editor: Value,
    events: Sender<Event>,
    ui: Window,
) -> Result<(Sender<Input>, thread::JoinHandle<()>)> {
    let (tx, rx) = mpsc::channel();
    let mut tab = Tab {
        id,
        ui,
        events: events.clone(),
        input: tx.clone(),
        route,
        panes: [Pane::new(false), Pane::new(true)],
        generation: 0,
        worker: None,
        serial: 0,
        current: None,
        pending: VecDeque::new(),
        copy: None,
        editor,
        editing: false,
        message: String::new(),
        unsent: Vec::new(),
    };
    let worker = thread::Builder::new()
        .name(format!("tab-{id}"))
        .spawn(move || {
            let _completion = Completion(id, events);
            tab.run(&profile, &rx);
            drop(tab);
        })?;
    Ok((tx, worker))
}

impl Tab {
    fn run(&mut self, profile: &Session, rx: &mpsc::Receiver<Input>) {
        let c = &profile.connection;
        let tooltip = format!("{} · {}@{}:{}", c.protocol, c.user, profile.host, c.port);
        self.ui.send(&json!({"op":"open","tab":self.id,"name":profile.name,"protocol":c.protocol,
            "tooltip":tooltip,"localPath":if profile.last_local.is_empty(){&c.local}else{&profile.last_local},
            "remotePath":if profile.last_remote.is_empty(){&c.remote}else{&profile.last_remote}}));
        self.pending
            .push_back(Job::list(false, &c.local, &profile.last_local));
        self.pending
            .push_back(Job::list(true, &c.remote, &profile.last_remote));
        self.advance();
        while let Ok(input) = rx.recv() {
            let result = match input {
                Input::Close => {
                    self.close(rx);
                    return;
                }
                Input::Request(req) => self.request(&req),
                Input::Settings(settings) => {
                    self.editor = settings;
                    if self.editing {
                        self.edit(&json!({"kind":"configure","settings":self.editor}))
                    } else {
                        Ok(())
                    }
                }
                Input::Reply(generation, data) if generation == self.generation => self.reply(data),
                Input::Stopped(generation, _) if generation == self.generation => {
                    self.worker.take();
                    self.copy = None;
                    self.editing = false;
                    self.pending.clear();
                    if let Some((_, job)) = self.current.take() {
                        self.failed(&job, "Ошибка чтения каталога");
                    }
                    Err(anyhow::anyhow!(
                        "Потеряно соединение с файловым процессом Rust."
                    ))
                }
                _ => continue,
            };
            if let Err(e) = result {
                self.error(&e);
            }
            self.advance();
        }
    }

    fn close(&mut self, rx: &mpsc::Receiver<Input>) {
        // EOF asks the worker to finish active writes and recheck all edited
        // files. Keep draining its pipe through the final unsent notification.
        if let Some(worker) = &mut self.worker {
            worker.pipe.take();
            while let Ok(input) = rx.recv() {
                match input {
                    Input::Stopped(gen_id, clean) if gen_id == self.generation => {
                        if !clean {
                            self.ui
                                .notice("TwinSCP", "Ошибка завершения файлового процесса.");
                        }
                        break;
                    }
                    Input::Reply(gen_id, data)
                        if gen_id == self.generation && data.get("event").is_some() =>
                    {
                        self.event(&data);
                    }
                    _ => (),
                }
            }
        }
        if !self.unsent.is_empty() {
            self.ui.notice(
                "TwinSCP — локальные копии",
                &format!(
                    "Изменения не отправлены. Рабочие копии сохранены на диске.\n\n{}",
                    self.unsent.join("\n")
                ),
            );
        }
    }

    fn send(&mut self, mut data: Value) -> Result<u64> {
        if self.worker.is_none() {
            self.generation += 1;
            self.worker = Some(Worker::start(
                self.route.config()?,
                self.input.clone(),
                self.generation,
            )?);
        }
        self.serial += 1;
        data["id"] = self.serial.into();
        let pipe = self
            .worker
            .as_mut()
            .and_then(|w| w.pipe.as_mut())
            .context("Файловый процесс завершился.")?;
        ipc::frame(pipe, &data, None)?;
        Ok(self.serial)
    }

    fn error(&mut self, error: &anyhow::Error) {
        self.message = format!("{error:#}");
        self.ui.notice("TwinSCP — ошибка", &self.message);
    }

    fn advance(&mut self) {
        while self.current.is_none() {
            let Some(job) = self.pending.pop_front() else {
                break;
            };
            match self.send(job.request.clone()) {
                Ok(id) => {
                    job.title.clone_into(&mut self.message);
                    self.current = Some((id, job));
                }
                Err(e) => {
                    self.failed(&job, "Ошибка чтения каталога");
                    self.error(&e);
                }
            }
        }
        let count;
        let (message, percent) = if let Some(copy) = &self.copy {
            (&copy.message, copy.percent)
        } else if self.unsent.is_empty() {
            (&self.message, 0)
        } else {
            count = format!("Не отправлено файлов: {}", self.unsent.len());
            (&count, 0)
        };
        self.ui.send(&json!({"op":"status","tab":self.id,"message":message,"busy":self.current.is_some() || self.copy.is_some(),"percent":percent,"unsent":self.unsent.join("\n")}));
    }

    fn edit(&mut self, action: &Value) -> Result<()> {
        self.send(json!({"op":"editor","action":action}))?;
        self.editing = true;
        Ok(())
    }

    fn request(&mut self, req: &Value) -> Result<()> {
        match req["op"].as_str() {
            Some("release") => {
                self.send(json!({"op":"release","token":req["token"]}))?;
            }
            Some("upload") if self.editing => self.edit(&json!({"kind":"flush"}))?,
            Some(op @ ("navigate" | "action")) => {
                let remote = req["remote"].as_bool().context("Не указана панель")?;
                let pane = &self.panes[usize::from(remote)];
                let other = &self.panes[usize::from(!remote)];
                if !pane.matches(&req["revision"])
                    || (req["key"] == 5 && !other.matches(&req["destination"]))
                {
                    self.message = "Каталог изменился. Повторите операцию.".into();
                    return Ok(());
                }
                if op == "navigate" {
                    self.pending
                        .push_back(Job::list(remote, &pane.navigate(req)?, ""));
                } else {
                    self.action(remote, req)?;
                }
            }
            _ => (),
        }
        Ok(())
    }

    fn action(&mut self, remote: bool, req: &Value) -> Result<()> {
        let pane = &self.panes[usize::from(remote)];
        let key = req["key"].as_u64().context("Не указана операция")?;
        let selection = &req["selection"];
        if matches!(key, 3 | 4 | 9) {
            let path = match pane.file(selection, key == 9) {
                Ok(path) => path,
                Err(reason) => {
                    self.message = reason.to_string();
                    return Ok(());
                }
            };
            match key {
                3 => self.pending.push_back(Job {
                    request: json!({"op":"preview","path":path,"remote":remote}),
                    title: "Открытие файла…",
                }),
                4 => self.edit(
                    &json!({"kind":"open","path":path,"remote":remote,"settings":self.editor}),
                )?,
                _ => self.pending.push_back(Job {
                    request: json!({"op":"permissions","path":path,"mode":null}),
                    title: "Чтение прав…",
                }),
            }
            return Ok(());
        }
        if self.current.is_some() || self.copy.is_some() || pane.folder.is_empty() {
            return Ok(());
        }
        let names = pane.selected(selection)?;
        ensure!(key == 7 || !names.is_empty(), "Выберите файл или папку");
        if key == 5 {
            let other = &self.panes[usize::from(!remote)];
            if other.folder.is_empty() {
                self.message = "Сначала откройте каталог назначения".into();
                return Ok(());
            }
            let folder = other.folder.clone();
            let id = self.send(
                json!({"op":"copy","remote":remote,"src":pane.folder,"dst":folder,"names":names}),
            )?;
            self.copy = Some(CopyJob {
                id,
                destination: !remote,
                folder,
                message: "Копирование…".into(),
                percent: 0,
            });
        } else {
            let value = req["value"].as_str().unwrap_or_default();
            let title = match key {
                6 if !value.is_empty() => "Переместить / переименовать",
                7 if !value.is_empty() => "Создать папку",
                8 if req["confirmed"] == true => "Удалить",
                _ => return Ok(()),
            };
            self.pending.push_back(Job {
                request: json!({"op":"mutate","path":pane.folder,"remote":remote,
                "names":names,"value":value,"key":key}),
                title,
            });
            self.pending.push_back(Job::list(remote, &pane.folder, ""));
        }
        Ok(())
    }

    fn event(&mut self, data: &Value) {
        match data["event"].as_str() {
            Some("unsent") => {
                if let Ok(paths) = serde_json::from_value(data["paths"].clone()) {
                    self.unsent = paths;
                }
            }
            Some("error") => self.ui.notice(
                "TwinSCP — редактирование",
                data["message"].as_str().unwrap_or_default(),
            ),
            Some("uploaded") => {
                let path = data["path"].as_str().unwrap_or_default();
                let attrs = &data["attrs"];
                self.panes[1].patch(&self.ui, self.id, path, attrs);
                let size = format_size(attrs["size"].as_u64().unwrap_or_default(), false);
                let text = format!(
                    "[{}] Загружено: {path} ({size})",
                    Local::now().format("%H:%M:%S")
                );
                self.ui.send(&json!({"op":"uploaded","message":text}));
            }
            _ => (),
        }
    }

    fn failed(&self, job: &Job, message: &str) {
        for remote in [false, true] {
            if job.listing(remote) {
                self.panes[usize::from(remote)].failed(&self.ui, self.id, message);
            }
        }
    }

    fn reply(&mut self, mut data: Value) -> Result<()> {
        if data.get("event").is_some() {
            self.event(&data);
            return Ok(());
        }
        let id = data["id"].as_u64().context("Нет номера запроса")?;
        if self.copy.as_ref().is_some_and(|job| job.id == id) {
            self.copy_reply(&data);
            return Ok(());
        }
        if self
            .current
            .as_ref()
            .is_some_and(|(active, _)| *active == id)
        {
            let (_, job) = self.current.take().context("Нет операции")?;
            if let Some(key) = data["unknown"].as_str() {
                let id = self.id;
                let tx = &self.events;
                // Retry only the initial read, never a mutating command.
                ensure!(job.listing(true), "Неизвестный ключ сервера.");
                if self.route.confirm(key, |req| ask(tx, id, req))? {
                    self.worker.take();
                    self.pending.push_front(job);
                } else {
                    self.message = "Подключение отменено".into();
                    self.failed(&job, &self.message);
                }
                return Ok(());
            }
            if let Some(error) = data["error"].as_str() {
                self.failed(&job, "Ошибка чтения каталога");
                bail!("{error}");
            }
            self.message = "Готово".into();
            let result = data["result"].take();
            match job.request["op"].as_str() {
                Some("list") => {
                    let remote = job.listing(true);
                    let folder = result[0].as_str().context("Нет пути каталога")?;
                    let _ = self
                        .events
                        .send(Event::Listed(self.id, remote, folder.to_owned()));
                    self.panes[usize::from(remote)].listing(&self.ui, self.id, result)?;
                }
                Some("permissions") => {
                    let path = job.request["path"].as_str().context("Нет пути")?;
                    self.panes[1].patch(&self.ui, self.id, path, &result);
                    if job.request["mode"].is_null() {
                        let reply = ask(
                            &self.events,
                            self.id,
                            json!({"dialog":"permissions","path":path,"mode":result}),
                        )?;
                        if let Some(mode) = reply["mode"].as_u64() {
                            self.pending.push_back(Job {
                                request: json!({"op":"permissions","path":path,"mode":mode}),
                                title: "Изменение прав…",
                            });
                        }
                    }
                }
                Some("preview") => self.ui.send(
                    &json!({"op":"preview","tab":self.id,"local":result["local"],
                    "path":result["path"],"token":result["token"]}),
                ),
                _ => self.message = "Операция завершена".into(),
            }
        } else if let Some(error) = data["error"].as_str() {
            bail!("{error}");
        }
        Ok(())
    }

    fn copy_reply(&mut self, data: &Value) {
        if let Some(progress) = data.get("progress") {
            if let Some(copy) = &mut self.copy {
                let sent = progress[1].as_u64().unwrap_or_default();
                let name = progress[0].as_str().unwrap_or_default();
                copy.message = format!("{name}   {}", format_size(sent, false));
                if let Some(total) = progress[2].as_u64() {
                    copy.message.push_str(" / ");
                    copy.message.push_str(&format_size(total, false));
                    copy.percent = sent.saturating_mul(100) / total.max(1);
                }
            }
            return;
        }
        let Some(copy) = self.copy.take() else {
            return;
        };
        if let Some(error) = data["error"].as_str() {
            self.message = "Ошибка копирования".into();
            self.ui.notice("TwinSCP — ошибка копирования", error);
        } else {
            self.message = "Копирование завершено".into();
        }
        let side = copy.destination;
        if self.panes[usize::from(side)].folder == copy.folder
            && !self
                .current
                .as_ref()
                .is_some_and(|(_, job)| job.listing(side))
            && !self.pending.iter().any(|job| job.listing(side))
        {
            self.pending.push_back(Job::list(side, &copy.folder, ""));
        }
    }
}

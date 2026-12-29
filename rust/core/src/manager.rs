//! The manager worker owns file and keyring changes. The host retains only
//! the session-only cache between separate manager windows.
use std::{collections::BTreeMap, fs, path::PathBuf};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{
    storage::{Session, Settings, Store, valid_proxy},
    vault::{self, SESSIONS, Vault},
    winscp,
};

type Host<'a> = dyn FnMut(Value) -> Result<Value> + 'a;

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Secrets {
    password: String,
    passphrase: String,
    proxy_password: String,
}

#[derive(Deserialize, Serialize)]
struct Form {
    #[serde(flatten)]
    profile: Session,
    #[serde(flatten)]
    secrets: Secrets,
}

fn new_id() -> String {
    Uuid::new_v4().simple().to_string()
}

impl Form {
    fn normalize(&mut self, store: &Store) -> Result<()> {
        let p = &mut self.profile;
        let c = &mut p.connection;
        for text in [
            &mut p.host,
            &mut p.name,
            &mut p.ca_file,
            &mut p.proxy_host,
            &mut p.proxy_user,
            &mut c.user,
            &mut c.local,
            &mut c.remote,
            &mut c.key,
        ] {
            *text = text.trim().to_owned();
        }
        ensure!(!p.host.is_empty(), "Укажите хост.");
        if p.name.is_empty() {
            p.name.clone_from(&p.host);
        }
        if c.protocol != "FTPS" {
            p.ca_file.clear();
            c.tls_mode = "explicit".into();
        }
        if matches!(c.protocol.as_str(), "FTP" | "FTPS") {
            c.auth = "password".into();
        }
        if c.auth == "agent" {
            c.use_config = true;
        }
        if c.auth != "password" {
            self.secrets.password.clear();
        }
        if c.auth == "key" {
            ensure!(!c.key.is_empty(), "Укажите файл приватного ключа.");
        } else {
            c.key.clear();
            self.secrets.passphrase.clear();
        }
        p.remember &= !self.secrets.password.is_empty() || !self.secrets.passphrase.is_empty();
        if matches!(p.proxy.as_str(), "" | "direct") {
            p.proxy_host.clear();
            p.proxy_user.clear();
        } else {
            ensure!(
                valid_proxy(&p.proxy) && !p.proxy_host.is_empty(),
                "Укажите хост прокси в разделе HTTP/SOCKS."
            );
        }
        if !matches!(p.proxy.as_str(), "SOCKS5" | "HTTP") {
            self.secrets.proxy_password.clear();
        }
        p.validate()?;
        ensure!(
            p.folder.is_empty() || store.folders.contains(&p.folder),
            "Папка не найдена."
        );
        p.last_local.clear();
        p.last_remote.clear();
        if p.id.is_empty() {
            p.id = new_id();
        } else {
            p.inherit_history(store.find(&p.id)?);
        }
        Ok(())
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Start,
    Select {
        id: String,
        folder: String,
    },
    Folder {
        folder: String,
        name: String,
        rename: bool,
    },
    Clone {
        id: String,
    },
    Delete {
        id: String,
        folder: String,
    },
    Import {
        path: PathBuf,
        source: String,
        target: String,
    },
    Save {
        form: Box<Form>,
    },
    Login {
        form: Box<Form>,
    },
    Probe {
        form: Box<Form>,
    },
    Settings {
        proxy: bool,
        refresh: bool,
        folder: String,
    },
}

fn inside(path: &str, folder: &str) -> bool {
    path == folder
        || path
            .strip_prefix(folder)
            .is_some_and(|s| s.starts_with('/'))
}

fn join(folder: &str, name: &str) -> String {
    if folder.is_empty() {
        name.into()
    } else {
        format!("{folder}/{name}")
    }
}

impl Store {
    fn find(&self, id: &str) -> Result<&Session> {
        self.sessions
            .iter()
            .find(|row| row.id == id)
            .context("Сессия не найдена.")
    }

    fn unique(&mut self, mut row: Session) {
        let base = row.name.clone();
        let mut i = 2;
        while self
            .sessions
            .iter()
            .any(|other| other.folder == row.folder && other.name == row.name)
        {
            row.name = format!("{base} ({i})");
            i += 1;
        }
        self.sessions.push(row);
    }

    fn folder(&mut self, folder: &str, name: &str, rename: bool) -> Result<String> {
        let name = name.trim();
        ensure!(
            !name.is_empty() && !name.contains(['/', '\\']),
            "Недопустимое или занятое имя."
        );
        ensure!(
            self.folders.contains(folder) || (!rename && folder.is_empty()),
            "Папка не найдена."
        );
        let parent = if rename {
            folder.rsplit_once('/').map_or("", |p| p.0)
        } else {
            folder
        };
        let path = join(parent, name);
        ensure!(
            !self.folders.contains(&path),
            "Недопустимое или занятое имя."
        );
        if rename {
            let change = |s: &str| {
                if inside(s, folder) {
                    s.replacen(folder, &path, 1)
                } else {
                    s.to_owned()
                }
            };
            self.folders = self.folders.iter().map(|f| change(f)).collect();
            for row in &mut self.sessions {
                row.folder = change(&row.folder);
            }
        }
        self.folders.insert(path.clone());
        Ok(path)
    }

    // Preorder with directories before profiles. Never send credentials or
    // connection details to the list delegate, even for collapsed groups.
    fn rows(&self) -> Vec<Value> {
        let mut children: BTreeMap<&str, Vec<(&str, &str, &str)>> = BTreeMap::new();
        for folder in &self.folders {
            let (parent, name) = folder.rsplit_once('/').unwrap_or(("", folder));
            children.entry(parent).or_default().push((name, folder, ""));
        }
        let mut sessions: Vec<_> = self.sessions.iter().collect();
        sessions.sort_by_cached_key(|s| s.name.to_lowercase());
        for s in sessions {
            children
                .entry(&s.folder)
                .or_default()
                .push((&s.name, &s.folder, &s.id));
        }
        let mut result = Vec::new();
        let mut stack: Vec<_> = children
            .remove("")
            .unwrap_or_default()
            .into_iter()
            .rev()
            .map(|r| (r, 0))
            .collect();
        while let Some(((name, folder, id), depth)) = stack.pop() {
            result.push(json!({"name":name,"folder":folder,"id":id,"depth":depth}));
            if id.is_empty() {
                let items = children.remove(folder).unwrap_or_default();
                stack.extend(items.into_iter().rev().map(|r| (r, depth + 1)));
            }
        }
        result
    }
}

struct Change {
    id: String,
    old: bool,
    remember: bool,
    secrets: Secrets,
}

#[derive(Default)]
pub struct Manager<V> {
    vault: V,
    path: PathBuf,
    settings: Settings,
    store: Store,
}

impl<V: Vault> Manager<V> {
    fn template(&self, folder: &str) -> Result<Value> {
        let mut defaults = self.settings.defaults.clone();
        defaults.resolve_port();
        let mut form = serde_json::to_value(defaults)?;
        form["folder"] = folder.into();
        form["proxy"] = "direct".into();
        form["id"] = "".into();
        Ok(form)
    }

    fn route(&self) -> String {
        let s = &self.settings;
        if s.proxy.is_empty() {
            "В настройках TwinSCP — прокси отключён, подключение напрямую".into()
        } else {
            format!(
                "В настройках TwinSCP — {} · {}:{}",
                s.proxy, s.proxy_host, s.proxy_port
            )
        }
    }

    fn select(&self, host: &mut Host, id: &str, folder: &str, rebuild: bool) -> Result<Value> {
        let mut out = json!({});
        if rebuild {
            out["rows"] = Value::Array(self.store.rows());
            out["folders"] = json!(self.store.folders);
            out["route"] = self.route().into();
        }
        if id.is_empty() {
            out["form"] = self.template(folder)?;
        } else {
            let row = self.store.find(id)?;
            let mut secrets: Secrets =
                serde_json::from_value(host(json!({"op":"recall","id":id}))?)?;
            if row.remember {
                let target = if row.connection.auth == "password" {
                    &mut secrets.password
                } else {
                    &mut secrets.passphrase
                };
                match self.vault.get(SESSIONS, id) {
                    Ok(Some(value)) => *target = value,
                    Ok(None) => out["message"] = "Пароль не найден в системном хранилище.".into(),
                    Err(e) => out["message"] = format!("Системное хранилище. {e:#}").into(),
                }
            }
            out["form"] = serde_json::to_value(Form {
                profile: row.clone(),
                secrets,
            })?;
        }
        Ok(out)
    }

    fn commit(&mut self, mut next: Store, host: &mut Host, changes: Vec<Change>) -> Result<()> {
        next.parents();
        let updates = changes.iter().filter(|c| c.old || c.remember).map(|c| {
            let password = if c.secrets.password.is_empty() {
                &c.secrets.passphrase
            } else {
                &c.secrets.password
            };
            (c.id.as_str(), c.remember.then_some(password.as_str()))
        });
        vault::commit(&self.vault, SESSIONS, updates, || next.save(&self.path))?;
        self.store = next;
        if !changes.is_empty() {
            let mut cache = BTreeMap::new();
            for mut c in changes {
                if c.remember {
                    c.secrets.password.clear();
                    c.secrets.passphrase.clear();
                }
                let keep = !c.secrets.password.is_empty()
                    || !c.secrets.passphrase.is_empty()
                    || !c.secrets.proxy_password.is_empty();
                cache.insert(c.id, keep.then_some(c.secrets));
            }
            host(json!({"op":"cache","edits":cache}))?;
        }
        Ok(())
    }

    fn save(&mut self, host: &mut Host, mut form: Form) -> Result<Value> {
        form.normalize(&self.store)?;
        let p = form.profile;
        ensure!(
            !self
                .store
                .sessions
                .iter()
                .any(|s| s.id != p.id && s.folder == p.folder && s.name == p.name),
            "Такое имя уже занято в этой папке."
        );
        let mut next = self.store.clone();
        let id = p.id.clone();
        let old = self.store.find(&id).is_ok_and(|s| s.remember);
        let change = Change {
            id: id.clone(),
            old,
            remember: p.remember,
            secrets: form.secrets,
        };
        if let Some(row) = next.sessions.iter_mut().find(|row| row.id == id) {
            *row = p;
        } else {
            next.sessions.push(p);
        }
        self.commit(next, host, vec![change])?;
        self.select(host, &id, "", true)
    }

    fn delete(&mut self, host: &mut Host, id: &str, folder: &str) -> Result<Value> {
        let mut next = self.store.clone();
        if id.is_empty() {
            ensure!(next.folders.contains(folder), "Папка не найдена.");
            next.folders.retain(|f| !inside(f, folder));
        } else {
            next.find(id)?;
        }
        let mut changes = vec![];
        next.sessions.retain(|s| {
            let remove = if id.is_empty() {
                inside(&s.folder, folder)
            } else {
                s.id == id
            };
            if remove {
                changes.push(Change {
                    id: s.id.clone(),
                    old: s.remember,
                    remember: false,
                    secrets: Secrets::default(),
                });
            }
            !remove
        });
        self.commit(next, host, changes)?;
        self.select(host, "", "", true)
    }

    fn import(
        &mut self,
        host: &mut Host,
        path: &std::path::Path,
        source: &str,
        target: &str,
    ) -> Result<Value> {
        let data = winscp::parse(&fs::read(path)?, source, target).map_err(anyhow::Error::msg)?;
        let mut msg = format!("Импортировано сессий: {}", data.sessions.len());
        if data.skipped_ftps > 0 {
            use std::fmt::Write;
            write!(
                msg,
                "\nПропущено сессий с неизвестным режимом FTPS: {}.",
                data.skipped_ftps
            )?;
        }
        let mut next = self.store.clone();
        let mut first = None;
        for profile in data.sessions {
            let mut row = serde_json::to_value(profile)?;
            let id = new_id();
            first.get_or_insert_with(|| id.clone());
            row["id"] = id.into();
            row["proxy"] = "direct".into();
            if row["key"] != "" {
                row["auth"] = "key".into();
            }
            next.unique(serde_json::from_value(row)?);
        }
        let mut out = if let Some(id) = first {
            self.commit(next, host, vec![])?;
            self.select(host, &id, "", true)?
        } else {
            json!({})
        };
        out["message"] = msg.into();
        Ok(out)
    }

    /// One command at a time, always on the manager worker thread.
    ///
    /// # Errors
    /// Invalid input, host errors and storage failures are returned to the UI.
    pub fn execute(&mut self, input: Value, host: &mut Host) -> Result<Value> {
        let command = serde_json::from_value(input)?;
        ensure!(
            !self.path.as_os_str().is_empty() || matches!(command, Command::Start),
            "Менеджер не открыт."
        );
        match command {
            Command::Start => {
                let path: PathBuf = serde_json::from_value(host(json!({"op":"start"}))?)?;
                self.settings = Settings::load(&path.with_file_name("settings.json"))?;
                self.store = Store::load(&path)?;
                self.path = path;
                self.select(host, "", "", true)
            }
            Command::Select { id, folder } => self.select(host, &id, &folder, false),
            Command::Folder {
                folder,
                name,
                rename,
            } => {
                let mut next = self.store.clone();
                let path = next.folder(&folder, &name, rename)?;
                self.commit(next, host, vec![])?;
                self.select(host, "", &path, true)
            }
            Command::Clone { id } => {
                let mut row = self.store.find(&id)?.clone();
                let mut next = self.store.clone();
                row.id = new_id();
                row.remember = false;
                row.last_local.clear();
                row.last_remote.clear();
                let focus = row.id.clone();
                next.unique(row);
                self.commit(next, host, vec![])?;
                self.select(host, &focus, "", true)
            }
            Command::Delete { id, folder } => self.delete(host, &id, &folder),
            Command::Import {
                path,
                source,
                target,
            } => self.import(host, &path, &source, &target),
            Command::Save { form } => self.save(host, *form),
            Command::Login { mut form } => {
                form.normalize(&self.store)?;
                host(json!({"op":"login","session":form}))?;
                Ok(json!({"close":true}))
            }
            Command::Probe { mut form } => {
                form.normalize(&self.store)?;
                host(json!({"op":"probe","session":form}))
            }
            Command::Settings {
                proxy,
                refresh,
                folder,
            } => {
                if host(json!({"op":"settings","proxy":proxy}))? != true {
                    return Ok(json!({}));
                }
                self.settings = Settings::load(&self.path.with_file_name("settings.json"))?;
                let mut out = json!({"route":self.route()});
                if refresh {
                    out["form"] = self.template(&folder)?;
                }
                Ok(out)
            }
        }
    }
}

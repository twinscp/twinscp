//! Persistent data shared with the Widgets client. Secrets are deliberately
//! absent from both file schemas.
use std::{
    collections::BTreeSet,
    fs, io,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tempfile::NamedTempFile;

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Existing settings.json flags"
)]
pub struct Connection {
    pub protocol: String,
    pub tls_mode: String,
    pub port: u16,
    pub user: String,
    pub local: String,
    pub remote: String,
    pub max_channels: u8,
    pub timeout: u16,
    pub auth: String,
    pub key: String,
    pub use_config: bool,
    pub keepalive: u32,
    pub strict: bool,
    pub remember_host: bool,
    pub remember_folders: bool,
}

impl Default for Connection {
    fn default() -> Self {
        Self {
            protocol: "SFTP".into(),
            tls_mode: "explicit".into(),
            port: 0,
            user: String::new(),
            local: String::new(),
            remote: String::new(),
            max_channels: 5,
            timeout: 0,
            auth: "password".into(),
            key: String::new(),
            use_config: true,
            keepalive: 30,
            strict: false,
            remember_host: false,
            remember_folders: true,
        }
    }
}

impl Connection {
    pub(crate) fn validate(&self) -> Result<()> {
        ensure!(
            matches!(self.protocol.as_str(), "SFTP" | "SCP" | "FTP" | "FTPS")
                && matches!(self.tls_mode.as_str(), "explicit" | "implicit"),
            "Проверьте протокол и режим TLS."
        );
        ensure!(
            (1..=32).contains(&self.max_channels),
            "Лимит соединений должен быть от 1 до 32."
        );
        ensure!(
            self.timeout <= 600 && self.keepalive <= 86400,
            "Проверьте тайм-аут и интервал keep-alive."
        );
        ensure!(
            matches!(self.auth.as_str(), "password" | "agent" | "key"),
            "Неизвестный метод аутентификации SSH."
        );
        Ok(())
    }

    pub(crate) fn resolve_port(&mut self) {
        if self.port == 0 {
            self.port = match self.protocol.as_str() {
                "FTPS" if self.tls_mode == "implicit" => 990,
                "FTPS" | "FTP" => 21,
                _ => 22,
            }
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Existing settings.json flags"
)]
pub struct Settings {
    pub defaults: Connection,
    pub proxy: String,
    pub proxy_host: String,
    pub proxy_port: u16,
    pub proxy_user: String,
    pub proxy_remember: bool,
    pub editor: String,
    pub double_click: String,
    pub auto_upload: bool,
    pub retention_days: u16,
    pub show_hidden: bool,
    pub natural_sort: bool,
    pub folders_by_name: bool,
    pub size_in_bytes: bool,
    pub swap_panels: bool,
    pub wrap_text: bool,
    pub font_size: u8,
    pub tab_width: u8,
    pub fit_image: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            defaults: Connection::default(),
            proxy: String::new(),
            proxy_host: String::new(),
            proxy_port: 1080,
            proxy_user: String::new(),
            proxy_remember: false,
            editor: String::new(),
            double_click: "edit".into(),
            auto_upload: true,
            retention_days: 0,
            show_hidden: false,
            natural_sort: false,
            folders_by_name: false,
            size_in_bytes: false,
            swap_panels: false,
            wrap_text: false,
            font_size: 0,
            tab_width: 8,
            fit_image: true,
        }
    }
}

pub(crate) fn valid_proxy(proxy: &str) -> bool {
    matches!(proxy, "" | "HTTP" | "SOCKS4" | "SOCKS5")
}

impl Settings {
    pub(crate) fn validate(&self) -> Result<()> {
        self.defaults.validate()?;
        ensure!(
            matches!(self.double_click.as_str(), "edit" | "view"),
            "Проверьте параметры редактора."
        );
        ensure!(
            self.retention_days <= 365,
            "Срок хранения должен быть от 0 до 365 дней."
        );
        ensure!(
            valid_proxy(&self.proxy) && self.proxy_port != 0,
            "Проверьте тип и порт прокси."
        );
        ensure!(
            self.proxy.is_empty() || !self.proxy_host.trim().is_empty(),
            "Укажите хост прокси."
        );
        ensure!(
            self.font_size <= 48 && (1..=16).contains(&self.tab_width),
            "Проверьте размер шрифта и табуляцию."
        );
        Ok(())
    }

    pub(crate) fn load(path: &Path) -> Result<Self> {
        let input = read(path)?;
        ensure!(
            input.get("defaults").is_none_or(Value::is_object),
            "Ожидался объект defaults в settings.json."
        );
        let data: Self = serde_json::from_value(input)?;
        data.validate()?;
        Ok(data)
    }

    pub(crate) fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        let mut original = read(path)?;
        let map = original
            .as_object_mut()
            .context("Ожидался объект в settings.json.")?;
        for key in ["proxy_password", "password", "passphrase"] {
            map.remove(key);
        }
        // Keep extensions from other versions, including inside the template.
        let mut fields = serde_json::to_value(self)?;
        if let (Some(old), Some(new)) = (
            map.get("defaults").and_then(Value::as_object),
            fields["defaults"].as_object_mut(),
        ) {
            for (key, value) in old {
                if !matches!(key.as_str(), "password" | "passphrase" | "proxy_password") {
                    new.entry(key).or_insert_with(|| value.clone());
                }
            }
        }
        map.extend(serde_json::from_value::<serde_json::Map<String, Value>>(
            fields,
        )?);
        write(path, &original)
    }
}

fn default_proxy_port() -> u16 {
    1080
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub host: String,
    #[serde(flatten)]
    pub connection: Connection,
    #[serde(default)]
    pub ca_file: String,
    #[serde(default)]
    pub remember: bool,
    // Missing proxy in a legacy record means inherit, new forms use "direct".
    #[serde(default)]
    pub proxy: String,
    #[serde(default)]
    pub proxy_host: String,
    #[serde(default = "default_proxy_port")]
    pub proxy_port: u16,
    #[serde(default)]
    pub proxy_user: String,
    #[serde(default)]
    pub last_local: String,
    #[serde(default)]
    pub last_remote: String,
}

impl Session {
    pub(crate) fn validate(&self) -> Result<()> {
        self.connection.validate()?;
        ensure!(
            self.connection.port != 0 && self.proxy_port != 0,
            "Проверьте порт."
        );
        ensure!(
            self.proxy == "direct" || valid_proxy(&self.proxy),
            "Неизвестный тип прокси."
        );
        Ok(())
    }

    pub(crate) fn inherit_history(&mut self, old: &Self) {
        self.last_local.clear();
        self.last_remote.clear();
        let a = &self.connection;
        let b = &old.connection;
        if !a.remember_folders
            || !b.remember_folders
            || self.id != old.id
            || self.host != old.host
            || a.user != b.user
            || a.protocol != b.protocol
            || a.port != b.port
            || (a.protocol == "FTPS" && a.tls_mode != b.tls_mode)
        {
            return;
        }
        if a.local == b.local {
            self.last_local.clone_from(&old.last_local);
        }
        if a.remote == b.remote {
            self.last_remote.clone_from(&old.last_remote);
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Store {
    pub sessions: Vec<Session>,
    pub folders: BTreeSet<String>,
}

impl Store {
    pub fn load(path: &Path) -> Result<Self> {
        let mut data = read(path)?;
        if let Some(rows) = data.get_mut("sessions").and_then(Value::as_array_mut) {
            for row in rows {
                if let Some(obj) = row.as_object_mut() {
                    if obj.get("port").is_some_and(Value::is_null) {
                        obj.remove("port");
                    }
                    if obj
                        .get("auth")
                        .and_then(Value::as_str)
                        .is_none_or(str::is_empty)
                    {
                        let key = obj
                            .get("key")
                            .and_then(Value::as_str)
                            .is_some_and(|s| !s.is_empty());
                        obj.insert(
                            "auth".into(),
                            Value::from(if key { "key" } else { "password" }),
                        );
                    }
                }
            }
        }
        let mut store: Self = serde_json::from_value(data)?;
        let mut ids = BTreeSet::new();
        for row in &mut store.sessions {
            ensure!(
                !row.id.is_empty() && ids.insert(row.id.clone()),
                "Недопустимый или повторяющийся идентификатор сессии."
            );
            row.connection.resolve_port();
            row.validate()?;
        }
        store.parents();
        Ok(store)
    }

    pub fn parents(&mut self) {
        for row in &self.sessions {
            if !row.folder.is_empty() {
                self.folders.insert(row.folder.clone());
            }
        }
        for folder in self.folders.clone() {
            let mut current = folder.as_str();
            while let Some((parent, _)) = current.rsplit_once('/') {
                if parent.is_empty() || !self.folders.insert(parent.to_owned()) {
                    break;
                }
                current = parent;
            }
        }
        self.folders.remove("");
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        write(path, self)
    }
}

fn read(path: &Path) -> Result<Value> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let data: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))?;
            ensure!(data.is_object(), "Ожидался объект JSON.");
            Ok(data)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Value::Object(serde_json::Map::new())),
        Err(e) => Err(e.into()),
    }
}

fn write(path: &Path, data: &impl Serialize) -> Result<()> {
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.recursive(true).create(dir)?;
    let mut file = NamedTempFile::new_in(dir)?;
    serde_json::to_writer_pretty(&mut file, data)?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|e| e.error)?;
    Ok(())
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Request {
    Load {
        path: PathBuf,
    },
    Save {
        path: PathBuf,
        settings: Box<Settings>,
    },
    Check {
        path: PathBuf,
    },
    History {
        path: PathBuf,
        updates: Vec<Session>,
    },
}

/// Execute one storage request from the tab or preferences adapter.
///
/// # Errors
/// Invalid data or a failed file operation leaves the original file intact.
pub fn request(input: Value) -> Result<Value> {
    match serde_json::from_value(input)? {
        Request::Load { path } => return Ok(serde_json::to_value(Settings::load(&path)?)?),
        Request::Save { path, settings } => settings.save(&path)?,
        Request::Check { path } => {
            Store::load(&path)?;
        }
        Request::History { path, updates } => {
            // Patch only the closed tabs. Profiles could have been edited,
            // moved or removed in the manager while the tab was open.
            let mut store = Store::load(&path)?;
            let mut changed = false;
            for update in updates {
                if let Some(row) = store.sessions.iter_mut().find(|r| r.id == update.id) {
                    let mut compatible = row.clone();
                    compatible.inherit_history(&update);
                    for (dst, src) in [
                        (&mut row.last_local, compatible.last_local),
                        (&mut row.last_remote, compatible.last_remote),
                    ] {
                        if !src.is_empty() && *dst != src {
                            *dst = src;
                            changed = true;
                        }
                    }
                }
            }
            if changed {
                store.save(&path)?;
            }
        }
    }
    Ok(Value::Null)
}

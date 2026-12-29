//! Selection indices always refer to the unfiltered listing sent to `FileModel`.
use super::ipc::Window;
use anyhow::{Context, Result, bail, ensure};
use chrono::{DateTime, Local};
use serde_json::{Value, json};
use std::path::Path;

pub struct Pane {
    remote: bool,
    pub folder: String,
    revision: u64,
    rows: Vec<Value>,
}

fn date(entry: &mut Value) {
    let stamp = entry["modified"].as_i64().unwrap_or_default();
    let text = DateTime::from_timestamp(stamp, 0)
        .filter(|_| stamp != 0)
        .map(|t| t.with_timezone(&Local).format("%d.%m.%Y %H:%M").to_string())
        .unwrap_or_default();
    entry["date"] = Value::String(text);
}

impl Pane {
    pub fn new(remote: bool) -> Self {
        Self {
            remote,
            folder: String::new(),
            revision: 0,
            rows: Vec::new(),
        }
    }

    fn parent(&self) -> Option<&str> {
        if self.remote {
            let (head, _) = self.folder.rsplit_once('/')?;
            return (self.folder != "/").then_some(if head.is_empty() { "/" } else { head });
        }
        Path::new(&self.folder).parent()?.to_str()
    }

    fn join(&self, name: &str) -> Result<String> {
        if self.remote {
            if name.starts_with('/') || self.folder.is_empty() {
                return Ok(name.to_owned());
            }
            return Ok(format!("{}/{name}", self.folder.trim_end_matches('/')));
        }
        Ok(Path::new(&self.folder)
            .join(name)
            .to_str()
            .context("Недопустимый путь")?
            .to_owned())
    }

    pub fn listing(&mut self, ui: &Window, tab: i32, mut data: Value) -> Result<()> {
        data[0]
            .as_str()
            .context("Нет пути каталога")?
            .clone_into(&mut self.folder);
        let mut rows = data[1].take();
        self.rows = std::mem::take(rows.as_array_mut().context("Нет списка файлов")?);
        for entry in &mut self.rows {
            date(entry);
        }
        self.revision += 1;
        let head = json!({"op":"listing","tab":tab,"remote":self.remote,"revision":self.revision,
            "path":self.folder,"parent":self.parent().is_some()});
        let batch = Value::Array(std::mem::take(&mut self.rows));
        ui.emit(&head, Some(&batch));
        if let Value::Array(rows) = batch {
            self.rows = rows;
        }
        Ok(())
    }

    pub fn failed(&self, ui: &Window, tab: i32, message: &str) {
        ui.send(
            &json!({"op":"failed","tab":tab,"remote":self.remote,"revision":self.revision,
            "path":self.folder,"message":message}),
        );
    }

    pub fn patch(&mut self, ui: &Window, tab: i32, path: &str, attrs: &Value) {
        let Some((folder, name)) = path.rsplit_once('/') else {
            return;
        };
        if folder != self.folder.trim_end_matches('/') {
            return;
        }
        let Some((i, row)) = self
            .rows
            .iter_mut()
            .enumerate()
            .find(|(_, row)| row["name"] == name)
        else {
            return;
        };
        if let Some(mode) = attrs.as_u64() {
            row["mode"] =
                json!((row["mode"].as_u64().unwrap_or_default() & 0o170_000) | (mode & 0o7777));
            row["permissions_known"] = true.into();
        } else if attrs.is_object() {
            row["size"] = attrs["size"].clone();
            row["modified"] = attrs["modified"].clone();
            date(row);
        } else {
            return;
        }
        ui.emit(
            &json!({"op":"patch","tab":tab,"remote":true,"revision":self.revision,"index":i}),
            Some(row),
        );
    }

    pub fn matches(&self, revision: &Value) -> bool {
        revision == self.revision
    }

    fn entry(&self, index: &Value) -> Result<&Value> {
        index
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| self.rows.get(i))
            .context("Выделение устарело. Выберите файлы заново.")
    }

    pub fn selected(&self, selection: &Value) -> Result<Vec<String>> {
        selection["selected"]
            .as_array()
            .context("Нет выделения")?
            .iter()
            .map(|v| {
                Ok(self.entry(v)?["name"]
                    .as_str()
                    .context("Нет имени")?
                    .to_owned())
            })
            .collect()
    }

    fn path(&self, index: &Value, kinds: &[u64], message: &str) -> Result<String> {
        ensure!(!index.is_null(), "{message}");
        let entry = self.entry(index)?;
        let kind = entry["mode"].as_u64().unwrap_or_default() & 0o170_000;
        ensure!(kinds.contains(&kind), "{message}");
        self.join(entry["name"].as_str().context("Нет имени")?)
    }

    pub fn file(&self, selection: &Value, permissions: bool) -> Result<String> {
        if permissions {
            ensure!(self.remote, "Выберите файл или каталог на сервере");
            self.path(
                &selection["current"],
                &[0o100_000, 0o040_000],
                "Выберите файл или каталог на сервере",
            )
        } else {
            self.path(&selection["current"], &[0o100_000], "Выберите обычный файл")
        }
    }

    pub fn navigate(&self, msg: &Value) -> Result<String> {
        let text = msg["text"].as_str().unwrap_or_default();
        match msg["kind"].as_str() {
            Some("up") => Ok(self.parent().unwrap_or(&self.folder).to_owned()),
            Some("refresh") => Ok(if self.folder.is_empty() {
                text
            } else {
                &self.folder
            }
            .to_owned()),
            Some("address") if text.is_empty() || text.starts_with('~') => Ok(text.to_owned()),
            Some("address") => self.join(text),
            Some("child") => self.path(&msg["index"], &[0o040_000, 0o120_000], "Выберите каталог"),
            _ => bail!("Неизвестный переход"),
        }
    }
}

//! Shared operations for local paths and the three remote filesystem adapters.
use crate::{
    copy::{Progress, pump},
    ftp::Ftp,
    scp::Scp,
};
use anyhow::{Context, Result, bail, ensure};
use russh_sftp::{
    client::{SftpSession, error::Error},
    protocol::{FileAttributes, OpenFlags, StatusCode},
};
use serde::Serialize;
use std::{
    path::Path,
    time::{Duration, UNIX_EPOCH},
};
use tokio::{
    fs::{self, File},
    io::AsyncWriteExt,
};

pub const DIR: u32 = 0o040_000;
pub const FILE: u32 = 0o100_000;
pub const LINK: u32 = 0o120_000;

#[derive(Serialize)]
pub struct Entry {
    pub name: String,
    pub mode: u32,
    pub size: u64,
    pub modified: i64,
    pub hidden: bool,
    pub permissions_known: bool,
}
impl Entry {
    pub fn new(name: &str, mode: u32, size: u64, modified: i64) -> Self {
        Self {
            name: name.to_owned(),
            mode,
            size,
            modified,
            hidden: false,
            permissions_known: true,
        }
    }
    pub fn kind(&self) -> u32 {
        self.mode & 0o170_000
    }
    fn sftp(name: &str, a: &FileAttributes) -> Self {
        let mut e = Self::new(
            name,
            a.permissions.unwrap_or_default(),
            a.size.unwrap_or_default(),
            i64::from(a.mtime.unwrap_or_default()),
        );
        e.permissions_known = a.permissions.is_some();
        e
    }
    fn local(name: &str, a: &std::fs::Metadata) -> Self {
        let modified = a
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .and_then(|d| i64::try_from(d.as_secs()).ok())
            .unwrap_or_default();
        #[cfg(unix)]
        let (mode, hidden) = (std::os::unix::fs::MetadataExt::mode(a), false);
        #[cfg(windows)]
        let (mode, hidden) = {
            use std::os::windows::fs::MetadataExt;
            let attrs = a.file_attributes();
            let kind = if attrs & 0x400 != 0 {
                LINK
            } else if a.is_dir() {
                DIR
            } else {
                FILE
            };
            (
                kind | if a.permissions().readonly() {
                    0o444
                } else {
                    0o666
                },
                attrs & 2 != 0,
            )
        };
        Self {
            hidden,
            ..Self::new(name, mode, a.len(), modified)
        }
    }
}

pub fn validate(name: &str, local: bool) -> Result<()> {
    ensure!(
        !matches!(name, "" | "." | "..") && !name.contains(['\0', '/']),
        "Недопустимое имя файла: {name:?}"
    );
    if local && cfg!(windows) {
        let base = name
            .split('.')
            .next()
            .unwrap_or_default()
            .trim_end()
            .to_ascii_uppercase();
        let device = matches!(
            base.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        ) || base
            .strip_prefix("COM")
            .or_else(|| base.strip_prefix("LPT"))
            .is_some_and(|s| s.chars().count() == 1 && "123456789¹²³".contains(s));
        ensure!(
            !device
                && !name.ends_with(['.', ' '])
                && !name
                    .chars()
                    .any(|c| c.is_control() || "\\:*?\"<>|".contains(c)),
            "Недопустимое имя файла Windows: {name:?}"
        );
    }
    Ok(())
}

pub fn parent(path: &str) -> &str {
    path.rsplit_once('/')
        .map_or(".", |(s, _)| if s.is_empty() { "/" } else { s })
}
pub fn temporary(folder: &str) -> String {
    format!(
        "{}/twinscp-{}.part",
        folder.trim_end_matches('/'),
        uuid::Uuid::new_v4().simple()
    )
}

pub fn text(path: &Path) -> Result<String> {
    Ok(path
        .to_str()
        .context("Путь не представим в UTF-8")?
        .to_owned())
}

pub enum Files {
    Local,
    Sftp(SftpSession, Duration),
    Scp(Scp),
    Ftp(Box<Ftp>),
}

impl Files {
    pub fn join(&self, path: &str, name: &str) -> Result<String> {
        validate(name, matches!(self, Self::Local))?;
        self.resolve(path, name)
    }
    fn resolve(&self, path: &str, value: &str) -> Result<String> {
        if matches!(self, Self::Local) {
            text(&Path::new(path).join(value))
        } else if value.starts_with('/') {
            Ok(value.to_owned())
        } else {
            Ok(format!("{}/{value}", path.trim_end_matches('/')))
        }
    }

    pub async fn normalize(&mut self, path: &str) -> Result<String> {
        if matches!(self, Self::Local) {
            let path = if path.is_empty()
                || path == "~"
                || path.starts_with("~/")
                || path.starts_with("~\\")
            {
                std::env::home_dir()
                    .context("Нет домашнего каталога")?
                    .join(path.get(2..).unwrap_or_default())
            } else {
                path.into()
            };
            return text(&std::path::absolute(path)?);
        }
        let path = path.strip_prefix("~/").unwrap_or(path);
        let path = if matches!(path, "" | "~") { "." } else { path };
        let folder = match self {
            Self::Sftp(client, _) => client.canonicalize(path).await?,
            Self::Scp(c) => c.normalize(path).await?,
            Self::Ftp(c) => c.normalize(path).await?,
            Self::Local => bail!("Ожидался удалённый каталог"),
        };
        ensure!(
            folder.starts_with('/') && !folder.contains('\0'),
            "Некорректный путь сервера"
        );
        Ok(folder)
    }

    pub async fn list(&mut self, path: &str) -> Result<Vec<Entry>> {
        let rows = match self {
            Self::Local => {
                let mut dir = fs::read_dir(path).await?;
                let mut result = Vec::new();
                while let Some(file) = dir.next_entry().await? {
                    let name = file
                        .file_name()
                        .into_string()
                        .map_err(|_| anyhow::anyhow!("Имя файла не представимо в UTF-8"))?;
                    match file.metadata().await {
                        Ok(a) => result.push(Entry::local(&name, &a)),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
                        Err(e) => return Err(e.into()),
                    }
                }
                result
            }
            Self::Sftp(client, _) => client
                .read_dir(path)
                .await?
                .map(|e| Entry::sftp(&e.file_name(), &e.metadata()))
                .collect(),
            Self::Scp(c) => c.list(path).await?,
            Self::Ftp(c) => c.list(path).await?,
        };
        for e in &rows {
            validate(&e.name, false)?;
        }
        Ok(rows)
    }

    pub async fn stat(&mut self, path: &str) -> Result<Option<Entry>> {
        match self {
            Self::Local => match fs::symlink_metadata(path).await {
                Ok(a) => Ok(Some(Entry::local("", &a))),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e.into()),
            },
            Self::Sftp(client, _) => match client.symlink_metadata(path).await {
                Ok(a) => Ok(Some(Entry::sftp("", &a))),
                Err(Error::Status(status)) if status.status_code == StatusCode::NoSuchFile => {
                    Ok(None)
                }
                Err(e) => Err(e.into()),
            },
            Self::Scp(c) => c.stat(path).await,
            Self::Ftp(c) => c.stat(path).await,
        }
    }
    pub async fn required(&mut self, path: &str) -> Result<Entry> {
        self.stat(path)
            .await?
            .with_context(|| format!("Файл не найден: {path}"))
    }

    pub async fn permissions(&mut self, path: &str, new: Option<u32>) -> Result<Option<u32>> {
        let e = self.required(path).await?;
        ensure!(
            matches!(e.kind(), FILE | DIR),
            "Изменение прав доступно только для обычных файлов и каталогов"
        );
        if let Some(mode) = new {
            ensure!(mode <= 0o7777, "Недопустимый режим доступа");
            match self {
                Self::Sftp(c, _) => {
                    c.set_metadata(
                        path,
                        FileAttributes {
                            permissions: Some(mode),
                            ..Default::default()
                        },
                    )
                    .await?;
                }
                Self::Scp(c) => {
                    c.run(&["chmod", "--", &format!("{mode:o}"), path]).await?;
                }
                Self::Ftp(c) => c.ok(&format!("SITE CHMOD {mode:03o} {path}")).await?,
                Self::Local => bail!("Выберите файл на сервере"),
            }
            return Ok(Some(mode));
        }
        if !e.permissions_known
            && let Self::Ftp(c) = self
        {
            return c.permissions(path).await;
        }
        Ok(e.permissions_known.then_some(e.mode & 0o7777))
    }

    pub async fn mkdir(&mut self, path: &str) -> Result<()> {
        match self {
            Self::Local => fs::create_dir(path).await?,
            Self::Sftp(c, _) => c.create_dir(path).await?,
            Self::Scp(c) => {
                c.run(&["mkdir", "--", path]).await?;
            }
            Self::Ftp(c) => c.ok(&format!("MKD {path}")).await?,
        }
        Ok(())
    }
    async fn rename(&mut self, src: &str, dst: &str) -> Result<()> {
        ensure!(self.stat(dst).await?.is_none(), "Уже существует: {dst}");
        match self {
            Self::Local => fs::rename(src, dst).await?,
            Self::Sftp(c, _) => c.rename(src, dst).await?,
            Self::Scp(c) => c.rename(src, dst, false).await?,
            Self::Ftp(c) => c.rename(src, dst).await?,
        }
        Ok(())
    }
    async fn unlink(&mut self, path: &str, dir: bool) -> Result<()> {
        match self {
            Self::Local => {
                #[cfg(windows)]
                let dir = dir
                    || std::os::windows::fs::MetadataExt::file_attributes(
                        &fs::symlink_metadata(path).await?,
                    ) & 16
                        != 0;
                if dir {
                    fs::remove_dir(path).await?;
                } else {
                    fs::remove_file(path).await?;
                }
            }
            Self::Sftp(c, _) => {
                if dir {
                    c.remove_dir(path).await?;
                } else {
                    c.remove_file(path).await?;
                }
            }
            Self::Scp(c) => {
                c.run(&[if dir { "rmdir" } else { "unlink" }, "--", path])
                    .await?;
            }
            Self::Ftp(c) => {
                c.ok(&format!("{} {path}", if dir { "RMD" } else { "DELE" }))
                    .await?;
            }
        }
        Ok(())
    }
    async fn remove(&mut self, path: String) -> Result<()> {
        // Iterative postorder traversal. Never descend into symbolic links.
        let mut todo = vec![(path, false)];
        while let Some((path, visited)) = todo.pop() {
            if visited {
                self.unlink(&path, true).await?;
            } else if self.required(&path).await?.kind() == DIR {
                let children = self.list(&path).await?;
                todo.push((path.clone(), true));
                for e in children {
                    todo.push((self.join(&path, &e.name)?, false));
                }
            } else {
                self.unlink(&path, false).await?;
            }
        }
        Ok(())
    }
    pub async fn mutate(
        &mut self,
        key: u8,
        path: &str,
        names: &[String],
        value: &str,
    ) -> Result<()> {
        if key == 7 {
            return self.mkdir(&self.join(path, value)?).await;
        }
        ensure!(!names.is_empty(), "Выберите файл или папку");
        for name in names {
            let src = self.join(path, name)?;
            match key {
                6 => {
                    ensure!(!value.is_empty(), "Укажите путь");
                    let mut dst = self.resolve(path, value)?;
                    if names.len() > 1 {
                        dst = self.join(&dst, name)?;
                    }
                    self.rename(&src, &dst).await?;
                }
                8 => self.remove(src).await?,
                _ => bail!("Неизвестная операция"),
            }
        }
        Ok(())
    }

    pub async fn download(
        &mut self,
        src: &str,
        dst: &str,
        len: u64,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        let mut out = File::create_new(dst).await?;
        let result = async {
            match self {
                Self::Local => bail!("Ожидался сетевой источник"),
                Self::Ftp(c) => c.download(src, &mut out, progress).await?,
                Self::Scp(c) => c.download(src, &mut out, progress).await?,
                Self::Sftp(c, wait) => {
                    let mut input = c.open(src).await?;
                    pump(&mut input, &mut out, progress, *wait).await?;
                    input.close().await?;
                }
            }
            out.flush().await?;
            ensure!(
                out.metadata().await?.len() == len,
                "Не совпадает размер скачанного файла: {src}"
            );
            Ok(())
        }
        .await;
        drop(out);
        if result.is_err() {
            let _ = fs::remove_file(dst).await;
        }
        result
    }
    pub async fn upload(
        &mut self,
        src: &str,
        dst: &str,
        len: u64,
        replace: bool,
        progress: &mut Progress<'_>,
    ) -> Result<()> {
        let mut input = File::open(src).await?;
        let old = self.stat(dst).await?;
        if replace {
            ensure!(
                old.as_ref().is_some_and(|e| e.kind() == FILE),
                "Удалённый путь больше не указывает на обычный файл"
            );
        } else {
            ensure!(old.is_none(), "Уже существует: {dst}");
        }
        match self {
            Self::Local => bail!("Ожидался сетевой получатель"),
            Self::Ftp(c) => c.upload(dst, &mut input, len, replace, progress).await?,
            Self::Scp(c) => {
                c.upload(dst, &mut input, len, old.as_ref(), progress)
                    .await?;
            }
            Self::Sftp(c, wait) => {
                let flags = OpenFlags::WRITE
                    | if replace {
                        OpenFlags::TRUNCATE
                    } else {
                        OpenFlags::CREATE | OpenFlags::EXCLUDE
                    };
                let mut out = c.open_with_flags(dst, flags).await?;
                let result = async {
                    let sent = pump(&mut input, &mut out, progress, *wait).await?;
                    out.close().await?;
                    ensure!(sent == len, "Файл изменился во время передачи");
                    Ok::<_, anyhow::Error>(())
                }
                .await;
                if !replace && result.is_err() {
                    let _ = c.remove_file(dst).await;
                }
                result?;
            }
        }
        Ok(())
    }
}

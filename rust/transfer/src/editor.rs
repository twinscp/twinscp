//! One serialized editor queue per tab, independent of navigation and F5.
//! Hashing and snapshot I/O run on a blocking worker, network operations
//! borrow normal foreground leases from the tab's existing pool.
use crate::{Command, Pool, emit, files, launcher, remote, workspace};
use anyhow::{Context, Result, ensure};
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::File,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant, SystemTime},
};
use tokio::{runtime::Handle, task::JoinHandle};

const POLL: Duration = Duration::from_millis(500);
const SETTLE: Duration = Duration::from_millis(120);

#[derive(Default, Deserialize)]
pub struct Settings {
    editor: String,
    auto_upload: bool,
    retention_days: u16,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Open {
        path: String,
        remote: bool,
        settings: Settings,
    },
    Configure {
        settings: Settings,
    },
    Flush,
}

enum Message {
    Request(Action),
    Changed(Vec<PathBuf>),
    Stop,
}

pub struct Queue {
    tx: Sender<Message>,
    closing: Arc<AtomicBool>,
    task: JoinHandle<()>,
}

impl Queue {
    pub fn start(pool: Arc<Pool>) -> Self {
        let (tx, rx) = mpsc::channel();
        let closing = Arc::new(AtomicBool::new(false));
        let editor = Editor {
            pool,
            tx: tx.clone(),
            closing: closing.clone(),
            runtime: Handle::current(),
            settings: Settings::default(),
            docs: BTreeMap::new(),
            unsent: Vec::new(),
            root: None,
            watcher: None,
        };
        let task = tokio::task::spawn_blocking(move || editor.run(&rx));
        Self { tx, closing, task }
    }

    pub fn send(&self, action: Action) -> Result<()> {
        self.tx
            .send(Message::Request(action))
            .map_err(|_| anyhow::anyhow!("Потеряна связь с редактором"))
    }

    pub async fn finish(mut self) -> Result<()> {
        self.closing.store(true, Ordering::Release);
        let _ = self.tx.send(Message::Stop);
        (&mut self.task).await?;
        Ok(())
    }
}

impl Drop for Queue {
    fn drop(&mut self) {
        // Also terminate the blocking worker if the IPC reader fails.
        self.closing.store(true, Ordering::Release);
        let _ = self.tx.send(Message::Stop);
    }
}

struct Editor {
    pool: Arc<Pool>,
    tx: Sender<Message>,
    closing: Arc<AtomicBool>,
    runtime: Handle,
    settings: Settings,
    docs: BTreeMap<String, Document>,
    unsent: Vec<PathBuf>,
    root: Option<PathBuf>,
    watcher: Option<RecommendedWatcher>,
}

#[derive(PartialEq, Eq, Clone, Copy)]
struct Version {
    size: u64,
    modified: SystemTime,
    created: Option<SystemTime>,
    #[cfg(unix)]
    inode: u64,
}

fn version(path: &Path) -> Result<Version> {
    // On Windows a handle to the destination can block MoveFileEx even
    // with FILE_SHARE_DELETE. Read its directory entry without opening it.
    #[cfg(windows)]
    let m = {
        let dir = path.parent().context("Нет рабочего каталога")?;
        let name = path.file_name().context("Нет имени файла")?;
        let mut entries = std::fs::read_dir(dir)?;
        loop {
            let item = entries
                .next()
                .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))??;
            if item.file_name() == name {
                break item.metadata()?;
            }
        }
    };
    #[cfg(not(windows))]
    let m = path.symlink_metadata()?;
    ensure!(m.is_file(), "Ожидался обычный файл: {}", path.display());
    Ok(Version {
        size: m.len(),
        modified: m.modified()?,
        created: m.created().ok(),
        #[cfg(unix)]
        inode: std::os::unix::fs::MetadataExt::ino(&m),
    })
}

type Hash = [u8; 32];

fn fingerprint(path: &Path, mut output: impl Write) -> io::Result<Hash> {
    let mut input = File::open(path)?;
    let mut buf = vec![0; 65536];
    let mut hash = Sha256::new();
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
        output.write_all(&buf[..n])?;
    }
    output.flush()?;
    Ok(hash.finalize().into())
}

struct Document {
    local: PathBuf,
    seen: Version,
    saved: Hash,
    observed: Hash,
    pending: Option<(Version, Instant)>,
    manual: bool,
    error: Option<String>,
}

impl Document {
    fn dirty(&self) -> bool {
        self.observed != self.saved || self.error.is_some()
    }

    fn check(
        &mut self,
        editor: &Editor,
        path: &str,
        notified: bool,
        final_check: bool,
    ) -> Result<()> {
        let current = match version(&self.local) {
            Ok(v) => v,
            Err(e)
                if !final_check
                    && e.downcast_ref::<io::Error>()
                        .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) =>
            {
                self.pending = None; // an atomic rename may still be in progress
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        if let Some((v, due)) = self.pending
            && v == current
            && !notified
        {
            if Instant::now() < due {
                return Ok(());
            }
        } else {
            if self.seen == current
                && !self.manual
                && !notified
                && self.pending.is_none()
                && (!final_check || fingerprint(&self.local, io::sink())? == self.observed)
            {
                return Ok(());
            }
            self.pending = Some((current, Instant::now() + SETTLE));
            return Ok(());
        }
        self.pending = None;
        let send = self.manual || editor.settings.auto_upload;
        let snapshot = if send {
            Some(tempfile::NamedTempFile::new_in(
                self.local.parent().context("Нет рабочего каталога")?,
            )?)
        } else {
            None
        };
        let digest = match &snapshot {
            Some(file) => fingerprint(&self.local, file.as_file())?,
            None => fingerprint(&self.local, io::sink())?,
        };
        if version(&self.local)? != current {
            self.pending = Some((current, Instant::now() + SETTLE));
            return Ok(());
        }
        let changed = digest != self.observed || current != self.seen;
        self.seen = current;
        if !self.manual && !changed {
            return Ok(());
        }
        self.manual = false;
        self.observed = digest;
        // After a failed transfer the server may have received partial data.
        if self.saved == digest && self.error.is_none() {
            return Ok(());
        }
        self.error = None;
        if let Some(snapshot) = snapshot {
            let attrs = editor.runtime.block_on(remote(
                &editor.pool,
                Command::Upload {
                    path: path.into(),
                    local: files::text(snapshot.path())?,
                },
            ))?;
            self.saved = digest;
            emit(&json!({"event":"uploaded","path":path,"attrs":attrs}));
            // Always inspect the working file again after a network wait.
            self.pending = Some((current, Instant::now()));
        }
        Ok(())
    }
}

fn watcher(tx: Sender<Message>) -> notify::Result<RecommendedWatcher> {
    notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        if let Ok(event) = result
            && matches!(
                event.kind,
                EventKind::Create(_) | EventKind::Modify(_) | EventKind::Remove(_)
            )
        {
            let _ = tx.send(Message::Changed(event.paths));
        }
    })
}

fn error(message: &str) {
    emit(&json!({"event":"error","message":message}));
}

impl Editor {
    fn open(&mut self, path: &str, remote_file: bool) -> Result<()> {
        let local = if !remote_file {
            PathBuf::from(path)
        } else if let Some(doc) = self.docs.get(path) {
            doc.local.clone()
        } else {
            let name = path.rsplit('/').next().context("Нет имени файла")?;
            files::validate(name, true)?;
            if self.root.is_none() {
                let root = workspace::temporary("edit-")?.keep();
                self.watcher = watcher(self.tx.clone()).ok();
                self.root = Some(root);
            }
            let folder =
                tempfile::tempdir_in(self.root.as_ref().context("Нет рабочего каталога")?)?;
            let local = folder.path().join(name);
            self.runtime.block_on(remote(
                &self.pool,
                Command::Download {
                    path: path.into(),
                    local: files::text(&local)?,
                },
            ))?;
            let seen = version(&local)?;
            let saved = fingerprint(&local, io::sink())?;
            // Register only after the download has closed. Otherwise our
            // own create/write notifications schedule a redundant read that
            // can race the editor's first atomic replacement on Windows.
            // Polling and the final digest pass also cover OS watch limits.
            if let Some(watcher) = &mut self.watcher {
                let _ = watcher.watch(folder.path(), RecursiveMode::NonRecursive);
            }
            // No implicit deletion on errors, aborted workers or shutdown.
            let _ = folder.keep();
            self.docs.insert(
                path.into(),
                Document {
                    local: local.clone(),
                    seen,
                    saved,
                    observed: saved,
                    pending: None,
                    manual: false,
                    error: None,
                },
            );
            local
        };
        if !self.closing.load(Ordering::Acquire) {
            launcher::launch(&self.settings.editor, &local)?;
        }
        Ok(())
    }

    fn request(&mut self, action: Action) {
        match action {
            Action::Open {
                path,
                remote,
                settings,
            } => {
                self.settings = settings;
                if !self.closing.load(Ordering::Acquire)
                    && let Err(e) = self.open(&path, remote)
                {
                    error(&format!("Не удалось открыть {path}\n{e:#}"));
                }
            }
            Action::Configure { settings } => self.settings = settings,
            Action::Flush => {
                for doc in self.docs.values_mut() {
                    doc.manual = true;
                }
            }
        }
    }

    fn scan(&mut self, changes: &[PathBuf], closing: bool) -> Option<Duration> {
        let mut next = None;
        let mut docs = std::mem::take(&mut self.docs);
        let mut dirty = Vec::new();
        for (path, doc) in &mut docs {
            if let Err(e) = doc.check(self, path, changes.contains(&doc.local), closing) {
                let message = format!("{e:#}");
                if doc.error.as_ref() != Some(&message) {
                    error(&format!(
                        "Не удалось загрузить {path}\n{message}\nРабочая копия: {}",
                        doc.local.display()
                    ));
                }
                doc.error = Some(message);
                doc.manual = false;
                doc.pending = None;
            }
            if doc.dirty() {
                dirty.push(doc.local.clone());
            }
            if let Some((_, due)) = doc.pending {
                next = Some(next.map_or(due, |old: Instant| old.min(due)));
            }
        }
        self.docs = docs;
        if dirty != self.unsent {
            emit(&json!({"event":"unsent","paths":dirty}));
            self.unsent = dirty;
        }
        next.map(|due| due.saturating_duration_since(Instant::now()))
    }

    fn cleanup(&self, root: &Path) -> io::Result<()> {
        let days = self.settings.retention_days;
        if self.unsent.is_empty() {
            return workspace::mark(root, None, days);
        }
        for doc in self.docs.values().filter(|d| !d.dirty()) {
            if let Some(folder) = doc.local.parent() {
                workspace::mark(root, Some(folder), days)?;
            }
        }
        Ok(())
    }

    fn run(mut self, rx: &Receiver<Message>) {
        let mut deadline = Instant::now() + POLL;
        loop {
            let mut paths = Vec::new();
            match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                Ok(Message::Request(action)) => self.request(action),
                Ok(Message::Changed(changed)) => {
                    // Ignore editor staging files and our own snapshots without
                    // postponing the periodic scan or a pending upload.
                    if Instant::now() < deadline
                        && !self.docs.values().any(|d| changed.contains(&d.local))
                    {
                        continue;
                    }
                    paths = changed;
                }
                Ok(Message::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => (),
            }
            deadline = Instant::now() + self.scan(&paths, false).unwrap_or(POLL).min(POLL);
        }
        while let Some(delay) = self.scan(&[], true) {
            std::thread::sleep(delay);
        }
        self.watcher = None;
        // Errors have already shown their recovery path. Show the final
        // reminder only for the remaining intentionally unsubmitted edits.
        let pending: Vec<_> = self
            .docs
            .values()
            .filter(|d| d.dirty() && d.error.is_none())
            .map(|d| &d.local)
            .collect();
        emit(&json!({"event":"unsent","paths":pending}));
        if let Some(root) = &self.root
            && let Err(e) = self.cleanup(root)
        {
            error(&format!("Не удалось пометить каталог для очистки: {e}"));
        }
    }
}

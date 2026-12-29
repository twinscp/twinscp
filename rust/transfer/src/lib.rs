//! `TwinSCP` worker process. stdin is a private pipe, never a command line.
//! One session per process, concurrent requests identified by an integer.
//! Only metadata and progress cross the IPC boundary.
#![forbid(unsafe_code)]
mod copy;
mod editor;
mod files;
mod ftp;
mod launcher;
mod listing;
mod pool;
mod route;
mod scp;
mod ssh;
mod workspace;

pub use launcher::valid_editor;
pub use workspace::expire_copies;

use anyhow::{Context, Result, ensure};
use files::{FILE, Files};
use pool::Pool;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    io::{self, BufRead, Write},
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default, Deserialize)]
struct Session {
    protocol: String,
    host: String,
    port: u16,
    user: String,
    password: String,
    auth: String,
    passphrase: String,
    #[serde(default)]
    identities: Vec<String>,
    #[serde(default)]
    trusted: Vec<String>,
    strict: bool,
    max_channels: usize,
    keepalive: u64,
    timeout: u64,
    tls_mode: String,
    ca_file: String,
    proxy: String,
    proxy_host: String,
    proxy_port: u16,
    proxy_user: String,
    proxy_password: String,
}

/// Test just the tunnel from an unsaved preferences draft. This is run on
/// a dedicated worker and never authenticates against the destination.
///
/// # Errors
/// Returns a validation, connection or proxy negotiation error.
pub fn probe_proxy(input: Value) -> Result<u128> {
    #[derive(Deserialize)]
    struct Probe {
        host: String,
        port: u16,
        proxy: String,
        proxy_host: String,
        proxy_port: u16,
        proxy_user: String,
        proxy_password: String,
    }
    let probe: Probe = serde_json::from_value(input)?;
    ensure!(
        matches!(probe.proxy.as_str(), "SOCKS4" | "SOCKS5" | "HTTP"),
        "Укажите прокси."
    );
    let host = probe.host.trim();
    let invalid = "Укажите имя хоста или IP-адрес без схемы и порта.";
    let host = if host.contains(':') {
        host.strip_prefix('[')
            .unwrap_or(host)
            .trim_end_matches(']')
            .parse::<std::net::Ipv6Addr>()
            .context(invalid)?
            .to_string()
    } else {
        ensure!(
            !host.is_empty()
                && !host
                    .chars()
                    .any(|c| c.is_whitespace() || "/@?#[]".contains(c)),
            "{invalid}"
        );
        host.to_owned()
    };
    let session = Session {
        host,
        port: probe.port,
        proxy: probe.proxy,
        proxy_host: probe.proxy_host.trim().into(),
        proxy_port: probe.proxy_port,
        proxy_user: probe.proxy_user.trim().into(),
        proxy_password: probe.proxy_password,
        timeout: 10,
        ..Session::default()
    };
    let start = Instant::now();
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(route::connect(&session, session.port))?;
    Ok(start.elapsed().as_millis())
}

impl Session {
    fn deadline(&self) -> Duration {
        Duration::from_secs(if self.timeout == 0 { 30 } else { self.timeout })
    }
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Command {
    Probe,
    Proxy,
    List {
        remote: bool,
        path: String,
        previous: String,
    },
    Mutate {
        remote: bool,
        key: u8,
        path: String,
        names: Vec<String>,
        value: String,
    },
    Permissions {
        path: String,
        mode: Option<u32>,
    },
    Editor {
        action: editor::Action,
    },
    Preview {
        path: String,
        remote: bool,
    },
    Release {
        token: String,
    },
    Download {
        path: String,
        local: String,
    },
    Upload {
        path: String,
        local: String,
    },
    Copy {
        remote: bool,
        src: String,
        dst: String,
        names: Vec<String>,
    },
}

#[derive(Deserialize)]
struct Request {
    id: u64,
    #[serde(flatten)]
    command: Command,
}

async fn listing(fs: &mut Files, path: &str) -> Result<Value> {
    let path = fs.normalize(path).await?;
    let entries = fs.list(&path).await?;
    Ok(json!([path, entries]))
}

async fn filesystem(fs: &mut Files, command: Command) -> Result<Value> {
    match command {
        Command::List { path, previous, .. } => {
            if !previous.is_empty() && path != previous {
                match listing(fs, &previous).await {
                    Ok(value) => return Ok(value),
                    Err(e)
                        if e.downcast_ref::<io::Error>().is_some_and(|err| {
                            matches!(
                                err.kind(),
                                io::ErrorKind::ConnectionReset
                                    | io::ErrorKind::TimedOut
                                    | io::ErrorKind::BrokenPipe
                            )
                        }) || e
                            .downcast_ref::<ftp::Reply>()
                            .is_some_and(|err| err.code != 550) =>
                    {
                        return Err(e);
                    }
                    Err(_) => (),
                }
            }
            listing(fs, &path).await
        }
        Command::Mutate {
            key,
            path,
            names,
            value,
            ..
        } => {
            fs.mutate(key, &path, &names, &value).await?;
            Ok(Value::Null)
        }
        Command::Probe => Ok(json!(fs.normalize(".").await?)),
        Command::Permissions { path, mode } => Ok(json!(fs.permissions(&path, mode).await?)),
        Command::Download { path, local } => {
            let entry = fs.required(&path).await?;
            ensure!(entry.kind() == FILE, "Выберите обычный файл");
            fs.download(&path, &local, entry.size, &mut |_| {}).await?;
            Ok(Value::Null)
        }
        Command::Upload { path, local } => {
            let source = Files::Local.required(&local).await?;
            ensure!(source.kind() == FILE, "Ожидался обычный файл");
            fs.upload(&local, &path, source.size, true, &mut |_| {})
                .await?;
            let attrs = fs.required(&path).await?;
            ensure!(
                attrs.size == source.size,
                "Не совпадает размер загруженного файла"
            );
            Ok(json!(attrs))
        }
        _ => anyhow::bail!("Неизвестная файловая операция"),
    }
}

type Previews = std::sync::Mutex<std::collections::HashMap<String, tempfile::TempDir>>;

async fn remote(pool: &Pool, cmd: Command) -> Result<Value> {
    let mut lease = pool.acquire(false).await?;
    let result = filesystem(&mut lease.files, cmd).await?;
    lease.reuse = true;
    Ok(result)
}

async fn execute(pool: &Pool, previews: &Previews, request: Request) -> Result<Value> {
    match request.command {
        Command::Preview {
            path,
            remote: fetch,
        } => {
            let token = uuid::Uuid::new_v4().simple().to_string();
            let local = if fetch {
                let folder = workspace::temporary("view-")?;
                let local = files::text(&folder.path().join("preview"))?;
                remote(
                    pool,
                    Command::Download {
                        path: path.clone(),
                        local: local.clone(),
                    },
                )
                .await?;
                previews
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .insert(token.clone(), folder);
                local
            } else {
                path.clone()
            };
            Ok(json!({"token":token, "path":path, "local":local}))
        }
        Command::Release { token } => {
            let temp = previews
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&token);
            drop(temp);
            Ok(Value::Null)
        }
        Command::Proxy => {
            let start = Instant::now();
            let _socket = route::connect(&pool.session, pool.session.port).await?;
            Ok(json!(start.elapsed().as_millis()))
        }
        Command::Copy {
            remote,
            src,
            dst,
            names,
        } => {
            copy::batch(pool, request.id, remote, &src, &dst, names).await?;
            Ok(Value::Null)
        }
        cmd @ (Command::List { remote: false, .. } | Command::Mutate { remote: false, .. }) => {
            filesystem(&mut Files::Local, cmd).await
        }
        cmd => remote(pool, cmd).await,
    }
}

fn emit(frame: &Value) {
    let mut out = io::stdout().lock();
    if serde_json::to_writer(&mut out, frame).is_ok() {
        let _ = out.write_all(b"\n").and_then(|()| out.flush());
    }
}

async fn respond(pool: Arc<Pool>, previews: Arc<Previews>, request: Request) {
    let id = request.id;
    let frame = match execute(&pool, &previews, request).await {
        Ok(value) => json!({"id":id,"result":value}),
        Err(e) => {
            if let Some(key) = e.downcast_ref::<ssh::UnknownKey>() {
                json!({"id":id,"unknown":key.0})
            } else {
                json!({"id":id,"error":format!("{e:#}")})
            }
        }
    };
    emit(&frame);
}

/// Run until the tab closes its pipe. Active writes finish before exit.
///
/// # Errors
/// Returns an error on a broken pipe or malformed configuration or command.
pub fn serve() -> Result<()> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(worker())
}

async fn worker() -> Result<()> {
    let mut lines = io::stdin().lock().lines();
    let session: Session =
        serde_json::from_str(&lines.next().context("Нет параметров подключения")??)?;
    ensure!(
        (1..=32).contains(&session.max_channels)
            && session.timeout <= 600
            && session.keepalive <= 86400,
        "Недопустимые параметры подключения"
    );
    ensure!(
        matches!(session.protocol.as_str(), "SFTP" | "SCP" | "FTP" | "FTPS"),
        "Неизвестный протокол"
    );
    let pool = Arc::new(Pool::new(session));
    drop(lines);
    // Keep monitoring tasks even when the GUI is waiting for a single reply.
    // A failed task must close the pipe instead of leaving that request stuck.
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    std::thread::Builder::new()
        .name("transport-read".into())
        .spawn(move || {
            for line in io::stdin().lock().lines() {
                if tx.blocking_send(line).is_err() {
                    break;
                }
            }
        })?;
    let mut editor = None;
    let previews = Arc::new(Previews::default());
    let mut tasks = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            Some(done) = tasks.join_next(), if !tasks.is_empty() => done?,
            line = rx.recv(), if tasks.len() < 16 => {
                let Some(line)=line else {break;};
                let request: Request = serde_json::from_str(&line?)?;
                if let Command::Editor { action } = request.command {
                    // Preserve the order of preferences, opens and flushes even
                    // when the network pool is busy with concurrent transfers.
                    let queue = editor.get_or_insert_with(|| editor::Queue::start(pool.clone()));
                    queue.send(action)?;
                    emit(&json!({"id":request.id,"result":null}));
                } else {
                    tasks.spawn(respond(pool.clone(), previews.clone(), request));
                }
            }
        }
    }
    if let Some(editor) = editor {
        editor.finish().await?;
    }
    while let Some(done) = tasks.join_next().await {
        done?;
    }
    Ok(())
}

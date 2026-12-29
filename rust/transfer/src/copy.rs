//! Streaming copy and directory expansion. Waiting navigation and editor
//! operations take priority over new bulk jobs in the channel pool.
use crate::{
    emit,
    files::{DIR, FILE, Files},
    pool::Pool,
};
use anyhow::{Result, bail, ensure};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::json;
use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    time::timeout,
};

pub type Progress<'a> = dyn FnMut(u64) + Send + 'a;

pub async fn pump(
    input: &mut (impl AsyncRead + Unpin),
    output: &mut (impl AsyncWrite + Unpin),
    progress: &mut Progress<'_>,
    wait: Duration,
) -> Result<u64> {
    let mut buffer = vec![0; 128 * 1024];
    let mut count = 0;
    loop {
        let n = timeout(wait, input.read(&mut buffer)).await??;
        if n == 0 {
            break;
        }
        timeout(wait, output.write_all(&buffer[..n])).await??;
        count += n as u64;
        progress(count);
    }
    timeout(wait, output.flush()).await??;
    Ok(count)
}

struct Stats {
    id: u64,
    batch: bool,
    copied: u64,
    done: usize,
    last: Option<Instant>,
}

impl Stats {
    fn report(&mut self, name: &str, sent: u64, len: u64, delta: u64) {
        self.copied += delta;
        if self
            .last
            .is_none_or(|t| t.elapsed() >= Duration::from_millis(100))
            || !self.batch && sent == len
        {
            let frame = if self.batch {
                json!([format!("Готово файлов: {}", self.done), self.copied, null])
            } else {
                json!([name, sent, len])
            };
            emit(&json!({"id":self.id,"progress":frame}));
            self.last = Some(Instant::now());
        }
    }
}

struct Job {
    src: String,
    dst: String,
    name: String,
}

async fn copy_one(
    pool: &Pool,
    remote: bool,
    job: Job,
    stats: &std::sync::Mutex<Stats>,
) -> Result<Vec<Job>> {
    let mut lease = pool.acquire(true).await?;
    let net = &mut lease.files;
    let mut local = Files::Local;
    let (reader, writer) = if remote {
        (&mut *net, &mut local)
    } else {
        (&mut local, &mut *net)
    };
    let src = reader.join(&job.src, &job.name)?;
    let dst = writer.join(&job.dst, &job.name)?;
    let entry = reader.required(&src).await?;
    let mut children = Vec::new();
    let stats = || {
        stats
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    };
    match entry.kind() {
        DIR => {
            stats().batch = true;
            writer.mkdir(&dst).await?;
            for e in reader.list(&src).await? {
                children.push(Job {
                    src: src.clone(),
                    dst: dst.clone(),
                    name: e.name,
                });
            }
        }
        FILE => {
            let mut last = 0;
            let mut report = |sent| {
                stats().report(&job.name, sent, entry.size, sent - last);
                last = sent;
            };
            if remote {
                net.download(&src, &dst, entry.size, &mut report).await?;
            } else {
                net.upload(&src, &dst, entry.size, false, &mut report)
                    .await?;
            }
            stats().done += 1;
        }
        _ => bail!("Копирование ссылок и специальных файлов не поддерживается: {src}"),
    }
    lease.reuse = true;
    Ok(children)
}

pub async fn batch(
    pool: &Pool,
    id: u64,
    remote: bool,
    src: &str,
    dst: &str,
    names: Vec<String>,
) -> Result<()> {
    ensure!(
        !src.is_empty() && !dst.is_empty() && !names.is_empty(),
        "Выберите файлы и каталог назначения"
    );
    let stats = std::sync::Mutex::new(Stats {
        id,
        batch: names.len() > 1,
        copied: 0,
        done: 0,
        last: None,
    });
    let mut todo: VecDeque<_> = names
        .into_iter()
        .map(|name| Job {
            src: src.to_owned(),
            dst: dst.to_owned(),
            name,
        })
        .collect();
    let mut running = FuturesUnordered::new();
    let mut error = None;
    let workers = pool.session.max_channels.saturating_sub(2).max(1);
    loop {
        while error.is_none() && running.len() < workers {
            let Some(job) = todo.pop_front() else {
                break;
            };
            running.push(copy_one(pool, remote, job, &stats));
        }
        // Drain already started writes on the first failure so their cleanup runs.
        match running.next().await {
            Some(Ok(children)) => todo.extend(children),
            Some(Err(e)) => {
                error.get_or_insert(e);
            }
            None => return error.map_or(Ok(()), Err),
        }
    }
}

//! Bound channels per tab. Only a lease may use its protocol state. A failed
//! or cancelled operation drops the channel instead of returning it to the pool.
use crate::{Session, files::Files, ftp, scp::Scp, ssh};
use anyhow::{Result, bail};
use russh_sftp::client::{Config, SftpSession};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::{sync::Notify, time::timeout};

#[derive(Default)]
struct State {
    idle: Vec<Files>,
    busy: usize,
    transfers: usize,
    waiting: usize,
    limit: usize,
    ssh: Option<ssh::Handle>,
}

pub struct Pool {
    pub session: Arc<Session>,
    state: Mutex<State>,
    opening: tokio::sync::Mutex<()>,
    changed: Notify,
}

pub struct Lease<'a> {
    pool: &'a Pool,
    bulk: bool,
    pub files: Files,
    pub reuse: bool,
}

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let mut state = self.pool.state();
        state.busy -= 1;
        state.transfers -= usize::from(self.bulk);
        if self.reuse {
            state
                .idle
                .push(std::mem::replace(&mut self.files, Files::Local));
        }
        drop(state);
        self.pool.changed.notify_waiters();
    }
}

impl Pool {
    pub fn new(session: Session) -> Self {
        Self {
            state: Mutex::new(State {
                limit: session.max_channels,
                ..State::default()
            }),
            session: Arc::new(session),
            opening: tokio::sync::Mutex::new(()),
            changed: Notify::new(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    async fn open(&self) -> Result<Files> {
        let s = &self.session;
        if matches!(s.protocol.as_str(), "FTP" | "FTPS") {
            return Ok(Files::Ftp(Box::new(
                ftp::Ftp::connect(Arc::clone(s)).await?,
            )));
        }
        let existing = self.state().ssh.clone();
        let ssh = if let Some(h) = existing {
            h
        } else {
            let h = ssh::connect(s).await?;
            if s.protocol == "SCP" {
                Scp {
                    ssh: h.clone(),
                    wait: s.deadline(),
                }
                .run(&["command", "-v", "scp"])
                .await?;
            }
            self.state().ssh = Some(h.clone());
            h
        };
        match s.protocol.as_str() {
            "SFTP" => {
                let channel = ssh.channel_open_session().await?;
                channel.request_subsystem(true, "sftp").await?;
                let cfg = Config {
                    request_timeout_secs: s.deadline().as_secs(),
                    ..Config::default()
                };
                let client = SftpSession::new_with_config(channel.into_stream(), cfg).await?;
                Ok(Files::Sftp(client, s.deadline()))
            }
            "SCP" => Ok(Files::Scp(Scp {
                ssh,
                wait: s.deadline(),
            })),
            _ => bail!("Неизвестный протокол"),
        }
    }

    fn available(&self, bulk: bool) -> bool {
        let mut state = self.state();
        if state.ssh.as_ref().is_some_and(|h| h.is_closed()) {
            if state.busy > 0 {
                return false;
            }
            state.idle.clear();
            state.ssh = None;
            state.limit = self.session.max_channels;
        }
        state.busy < state.limit
            && (!bulk
                || state.waiting == 0 && state.transfers < state.limit.saturating_sub(2).max(1))
    }

    async fn checkout(&self, bulk: bool) -> Result<Lease<'_>> {
        loop {
            let changed = self.changed.notified();
            let guard = self.opening.lock().await;
            if !self.available(bulk) {
                drop(guard);
                changed.await;
                continue;
            }
            let idle = self.state().idle.pop();
            let files = if let Some(mut slot) = idle {
                if let Files::Ftp(c) = &mut slot
                    && c.ok("NOOP").await.is_err()
                {
                    continue;
                }
                slot
            } else {
                match timeout(self.session.deadline(), self.open()).await? {
                    Ok(c) => c,
                    Err(e) => {
                        let limited = matches!(
                            e.downcast_ref::<russh::Error>(),
                            Some(russh::Error::ChannelOpenFailure(_))
                        ) || e
                            .downcast_ref::<ftp::Reply>()
                            .is_some_and(|r| r.code == 421);
                        let mut state = self.state();
                        if !limited || state.busy == 0 && state.idle.is_empty() {
                            return Err(e);
                        }
                        state.limit = state.busy + state.idle.len();
                        continue;
                    }
                }
            };
            let mut state = self.state();
            state.busy += 1;
            state.transfers += usize::from(bulk);
            return Ok(Lease {
                pool: self,
                bulk,
                files,
                reuse: false,
            });
        }
    }

    pub async fn acquire(&self, bulk: bool) -> Result<Lease<'_>> {
        if !bulk {
            self.state().waiting += 1;
        }
        let result = self.checkout(bulk).await;
        if !bulk {
            self.state().waiting -= 1;
            self.changed.notify_waiters();
        }
        result
    }
}

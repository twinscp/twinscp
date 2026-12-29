//! One authenticated SSH transport per session. Each lease owns an SFTP
//! subsystem or opens short-lived SSH exec channels for the SCP protocol.
use crate::{Session, route};
use anyhow::{Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use russh::client::KeyboardInteractiveAuthResponse as Response;
use russh::{
    client,
    keys::PublicKeyOrCertificate,
    keys::{self, PrivateKeyWithHashAlg, agent::client::AgentClient},
};
use std::{sync::Arc, time::Duration};

pub type Handle = Arc<client::Handle<Verifier>>;

#[derive(Debug)]
pub struct UnknownKey(pub String);
impl std::fmt::Display for UnknownKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Неизвестный ключ сервера")
    }
}
impl std::error::Error for UnknownKey {}

pub struct Verifier {
    trusted: Vec<String>,
    strict: bool,
}

impl client::Handler for Verifier {
    type Error = anyhow::Error;
    fn check_server_key(
        &mut self,
        presented: &PublicKeyOrCertificate,
    ) -> impl Future<Output = Result<bool>> + Send {
        std::future::ready(self.verify(presented))
    }
}
impl Verifier {
    fn verify(&self, presented: &PublicKeyOrCertificate) -> Result<bool> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = presented else {
            bail!("Сертификат SSH не поддерживается");
        };
        let encoded = STANDARD.encode(key.to_bytes()?);
        if self.trusted.is_empty() {
            ensure!(!self.strict, "Ключ сервера отсутствует в known_hosts");
            return Err(UnknownKey(key.to_openssh()?).into());
        }
        ensure!(
            self.trusted.contains(&encoded),
            "Ключ SSH-сервера изменился. Подключение отклонено."
        );
        Ok(true)
    }
}

async fn via_agent(client: &mut client::Handle<Verifier>, user: &str) -> Result<bool> {
    #[cfg(unix)]
    let mut agent = AgentClient::connect_env().await?;
    #[cfg(windows)]
    let mut agent = match AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        Ok(a) => a.dynamic(),
        Err(_) => AgentClient::connect_pageant().await?.dynamic(),
    };
    let hash = client.best_supported_rsa_hash().await?.flatten();
    for identity in agent.request_identities().await? {
        let key = identity.public_key().into_owned();
        if client
            .authenticate_publickey_with(user, key, hash, &mut agent)
            .await?
            .success()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

async fn login(s: &Session, ssh: &mut client::Handle<Verifier>) -> Result<bool> {
    match s.auth.as_str() {
        "password" => {
            if s.password.is_empty() && ssh.authenticate_none(&s.user).await?.success() {
                return Ok(true);
            }
            if ssh
                .authenticate_password(&s.user, &s.password)
                .await?
                .success()
            {
                return Ok(true);
            }
            // Some SSH servers accept a single password prompt via PAM.
            let response = ssh
                .authenticate_keyboard_interactive_start(&s.user, None::<String>)
                .await?;
            match response {
                Response::Success => Ok(true),
                Response::InfoRequest { prompts, .. } if prompts.len() == 1 && !prompts[0].echo => {
                    Ok(matches!(
                        ssh.authenticate_keyboard_interactive_respond(vec![s.password.clone()])
                            .await?,
                        Response::Success
                    ))
                }
                _ => Ok(false),
            }
        }
        "key" | "agent" => {
            if s.auth == "agent" && via_agent(ssh, &s.user).await.unwrap_or(false) {
                return Ok(true);
            }
            let hash = ssh.best_supported_rsa_hash().await?.flatten();
            for path in &s.identities {
                let password = (!s.passphrase.is_empty()).then_some(s.passphrase.as_str());
                let key = match keys::load_secret_key(path, password) {
                    Err(_) if s.auth == "agent" => continue,
                    result => result?,
                };
                if ssh
                    .authenticate_publickey(
                        &s.user,
                        PrivateKeyWithHashAlg::new(Arc::new(key), hash),
                    )
                    .await?
                    .success()
                {
                    return Ok(true);
                }
            }
            Ok(false)
        }
        _ => bail!("Неизвестный метод аутентификации SSH"),
    }
}

pub async fn connect(s: &Session) -> Result<Handle> {
    let stream = route::connect(s, s.port).await?;
    let mut config = client::Config::default();
    config.keepalive_interval = (s.keepalive > 0).then(|| Duration::from_secs(s.keepalive));
    // A server can advertise several host keys. Prefer a known algorithm
    // before comparing the actual key bytes in the verifier.
    let known: Vec<_> = s
        .trusted
        .iter()
        .filter_map(|encoded| {
            keys::parse_public_key_base64(encoded)
                .ok()
                .map(|k| k.algorithm())
        })
        .collect();
    if !known.is_empty() {
        config.preferred.key.to_mut().sort_by_key(|candidate| {
            !known.iter().any(|key| {
                key == candidate
                    || matches!(
                        (key, candidate),
                        (keys::Algorithm::Rsa { .. }, keys::Algorithm::Rsa { .. })
                    )
            })
        });
    }
    let verifier = Verifier {
        trusted: s.trusted.clone(),
        strict: s.strict,
    };
    let mut handle = client::connect_stream(Arc::new(config), stream, verifier).await?;
    ensure!(login(s, &mut handle).await?, "SSH: ошибка аутентификации");
    Ok(Arc::new(handle))
}

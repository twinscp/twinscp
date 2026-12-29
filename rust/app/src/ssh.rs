//! Resolve the same connection fields as the original desktop adapter.
//! Configuration is data only: never launch a shell from an SSH directive.
use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use hmac::{Hmac, KeyInit, Mac};
use serde_json::{Value, json};
use sha1::Sha1;
use ssh_key::{HashAlg, PublicKey};
use std::{
    env, fs,
    io::Write,
    path::{Path, PathBuf},
    sync::Mutex,
};
use twinscp_core::{preferences::Preferences, storage::Session};

static HOSTS: Mutex<()> = Mutex::new(());

fn expand(path: &str, home: &Path) -> String {
    if path == "~" || path.starts_with("~/") || path.starts_with("~\\") {
        return home
            .join(path.get(2..).unwrap_or_default())
            .to_string_lossy()
            .into_owned();
    }
    path.to_owned()
}

fn current_user() -> Option<String> {
    for name in ["LOGNAME", "USER", "LNAME", "USERNAME"] {
        if let Ok(value) = env::var(name)
            && !value.is_empty()
        {
            return Some(value);
        }
    }
    // A login environment is not guaranteed (for example, in containers).
    // Ask the Unix account database without a shell or a user-controlled PATH.
    #[cfg(unix)]
    {
        let out = std::process::Command::new("/usr/bin/id")
            .arg("-un")
            .output()
            .ok()?;
        let user = String::from_utf8(out.stdout).ok()?;
        if out.status.success() && !user.trim().is_empty() {
            return Some(user.trim_end().to_owned());
        }
    }
    None
}

fn wildcard(pattern: &str, host: &str) -> bool {
    let (pattern, host) = (pattern.as_bytes(), host.as_bytes());
    let (mut p, mut h) = (0, 0);
    let mut star = None;
    while h < host.len() {
        if pattern.get(p) == Some(&b'*') {
            p += 1;
            star = Some((p, h));
        } else if pattern
            .get(p)
            .is_some_and(|c| *c == b'?' || c.eq_ignore_ascii_case(&host[h]))
        {
            p += 1;
            h += 1;
        } else if let Some((next, start)) = star {
            p = next;
            h = start + 1;
            star = Some((next, h));
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

fn matches_host(patterns: &str, host: &str) -> bool {
    let mut found = false;
    for pattern in patterns.split_whitespace() {
        let pattern = pattern.trim_matches('"');
        if pattern.starts_with('#') {
            break;
        }
        let negated = pattern.starts_with('!');
        if wildcard(pattern.trim_start_matches('!'), host) {
            if negated {
                return false;
            }
            found = true;
        }
    }
    found
}

#[derive(Default)]
struct Options {
    host: Option<String>,
    port: Option<u16>,
    user: Option<String>,
    identities: Vec<String>,
}

fn options(text: &str, alias: &str) -> Result<Options> {
    let mut cfg = Options::default();
    let mut active = true;
    for line in text.lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        let raw = value.trim_start().trim_start_matches('=').trim_start();
        let value = if let Some(s) = raw.strip_prefix('"') {
            s.split_once('"')
                .context("Незакрытые кавычки в ~/.ssh/config")?
                .0
        } else {
            raw.split_once(" #").map_or(raw, |x| x.0).trim()
        };
        match key.to_ascii_lowercase().as_str() {
            "host" => active = matches_host(raw, alias),
            "match" => {
                active = value.eq_ignore_ascii_case("all")
                    || value
                        .strip_prefix("host ")
                        .is_some_and(|h| matches_host(h, alias));
            }
            "hostname" if active && cfg.host.is_none() => {
                cfg.host = Some(value.replace("%h", alias));
            }
            "port" if active && cfg.port.is_none() => {
                cfg.port = Some(value.parse().context("Проверьте Port в ~/.ssh/config")?);
            }
            "user" if active && cfg.user.is_none() => cfg.user = Some(value.to_owned()),
            "identityfile" if active && value != "none" => cfg.identities.push(value.to_owned()),
            _ => (),
        }
    }
    Ok(cfg)
}

fn host_hash(salt: &[u8], host: &str) -> Result<Hmac<Sha1>> {
    Ok(Hmac::<Sha1>::new_from_slice(salt)
        .map_err(|_| anyhow::anyhow!("Ошибка known_hosts"))?
        .chain_update(host.as_bytes()))
}

fn matches_entry(pattern: &str, host: &str) -> bool {
    if let Some((salt, tag)) = pattern.strip_prefix("|1|").and_then(|s| s.split_once('|')) {
        let (Ok(salt), Ok(tag)) = (STANDARD.decode(salt), STANDARD.decode(tag)) else {
            return false;
        };
        return host_hash(&salt, host).is_ok_and(|hash| hash.verify_slice(&tag).is_ok());
    }
    pattern == host
}

fn read_optional(path: &Path) -> Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("Не удалось прочитать {}", path.display())),
    }
}

struct Trust {
    name: String,
    home: PathBuf,
    remember: bool,
    strict: bool,
    pin: Option<String>,
}

impl Trust {
    fn keys(&self) -> Result<Vec<String>> {
        let mut keys = Vec::new();
        for path in [
            self.home.join(".ssh/known_hosts"),
            self.home.join(".config/twinscp/known_hosts"),
        ] {
            for line in read_optional(&path)?.lines() {
                let mut fields = line.split_whitespace();
                let Some(names) = fields.next() else { continue };
                if names.starts_with('#')
                    || !names
                        .split(',')
                        .any(|entry| matches_entry(entry, &self.name))
                {
                    continue;
                }
                let key = fields.nth(1).context("Неполная запись known_hosts")?;
                PublicKey::from_bytes(&STANDARD.decode(key)?)
                    .context("Недопустимый ключ в known_hosts")?;
                keys.push(key.to_owned());
            }
        }
        if let Some(pin) = &self.pin {
            ensure!(
                keys.is_empty() || keys.contains(pin),
                "Ключ или адрес SSH-сервера изменился."
            );
            return Ok(vec![pin.clone()]);
        }
        Ok(keys)
    }

    fn confirm(&mut self, public: &str, ask: impl FnOnce(Value) -> Result<Value>) -> Result<bool> {
        ensure!(
            !self.strict && self.pin.is_none(),
            "Ключ SSH-сервера изменился."
        );
        let key = PublicKey::from_openssh(public)?;
        let encoded = STANDARD.encode(key.to_bytes()?);
        let scope = if self.remember {
            "Сохранить ключ в known_hosts TwinSCP?"
        } else {
            "Доверять для этого подключения?"
        };
        let text = format!(
            "{}\n{}  {}\n\nСверьте отпечаток ключа. {scope}",
            self.name,
            key.algorithm(),
            key.fingerprint(HashAlg::Sha256)
        );
        let answer = ask(
            json!({"dialog":"message","caption":"Неизвестный ключ сервера","text":text,"question":true}),
        )?;
        if answer != true {
            return Ok(false);
        }
        let _lock = HOSTS
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let known = self.keys()?;
        ensure!(
            known.is_empty() || known.contains(&encoded),
            "Ключ SSH-сервера изменился."
        );
        if self.remember && known.is_empty() {
            let path = self.home.join(".config/twinscp/known_hosts");
            let mut salt = [0u8; 20];
            getrandom::fill(&mut salt)
                .map_err(|_| anyhow::anyhow!("Не удалось создать соль known_hosts"))?;
            let hash = host_hash(&salt, &self.name)?.finalize().into_bytes();
            let entry = format!(
                "|1|{}|{} {} {}\n",
                STANDARD.encode(salt),
                STANDARD.encode(hash),
                key.algorithm(),
                encoded
            );
            let mut dir = fs::DirBuilder::new();
            let mut open = fs::OpenOptions::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
                dir.mode(0o700);
                open.mode(0o600);
            }
            dir.recursive(true)
                .create(path.parent().context("Нет каталога known_hosts")?)?;
            let old = read_optional(&path)?;
            let mut file = open.append(true).create(true).open(path)?;
            if !old.is_empty() && !old.ends_with('\n') {
                file.write_all(b"\n")?;
            }
            file.write_all(entry.as_bytes())?;
            file.sync_all()?;
        }
        self.pin = Some(encoded);
        Ok(true)
    }
}

/// A tab's route and resolved host are immutable. Re-read `known_hosts` before
/// restarting a worker, without silently changing a user-approved host or key.
pub struct Route {
    data: Value,
    trust: Option<Trust>,
}

impl Route {
    pub fn new(mut data: Value, prefs: &Preferences, home: &Path) -> Result<Self> {
        let row: Session = serde_json::from_value(data.clone())?;
        let c = &row.connection;
        let s = &prefs.settings;
        if row.proxy.is_empty() {
            data["proxy"] = json!(s.proxy);
            data["proxy_host"] = json!(s.proxy_host);
            data["proxy_user"] = json!(s.proxy_user);
            data["proxy_port"] = json!(s.proxy_port);
            data["proxy_password"] = json!(prefs.proxy_password);
        } else if row.proxy == "direct" {
            data["proxy"] = json!("");
        }
        if data["proxy"] == "" || data["proxy"] == "SOCKS4" {
            data["proxy_password"] = json!("");
        }
        data["ca_file"] = json!(expand(&row.ca_file, home));
        if !matches!(c.protocol.as_str(), "SFTP" | "SCP") {
            return Ok(Self { data, trust: None });
        }
        let ssh = home.join(".ssh");
        let cfg = if c.use_config || c.auth == "agent" {
            options(&read_optional(&ssh.join("config"))?, &row.host)?
        } else {
            Options::default()
        };
        let host = cfg.host.as_deref().unwrap_or(&row.host);
        let port = if c.port == 22 {
            cfg.port.unwrap_or(22)
        } else {
            c.port
        };
        ensure!(port > 0, "Недопустимый порт SSH.");
        let user = if c.user.is_empty() {
            cfg.user
                .or_else(current_user)
                .context("Укажите пользователя SSH.")?
        } else {
            c.user.clone()
        };
        let mut identities = Vec::new();
        if c.auth == "key" {
            ensure!(!c.key.is_empty(), "Укажите файл приватного ключа.");
            identities.push(expand(&c.key, home));
        } else if c.auth == "agent" {
            for path in cfg.identities {
                let path = path
                    .replace("%h", host)
                    .replace("%r", &user)
                    .replace("%p", &port.to_string())
                    .replace("%d", &home.to_string_lossy());
                identities.push(expand(&path, home));
            }
            identities.extend(
                ["id_ed25519", "id_ecdsa", "id_rsa"]
                    .map(|file| ssh.join(file).to_string_lossy().into_owned()),
            );
        }
        data["host"] = json!(host);
        data["port"] = json!(port);
        data["user"] = json!(user);
        data["identities"] = json!(identities);
        let name = if port == 22 {
            host.to_owned()
        } else {
            format!("[{host}]:{port}")
        };
        Ok(Self {
            data,
            trust: Some(Trust {
                name,
                home: home.to_owned(),
                strict: c.strict,
                remember: c.remember_host,
                pin: None,
            }),
        })
    }

    pub fn config(&mut self) -> Result<&Value> {
        if let Some(trust) = &self.trust {
            let _lock = HOSTS
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            self.data["trusted"] = json!(trust.keys()?);
        }
        Ok(&self.data)
    }

    pub fn confirm(&mut self, key: &str, ask: impl FnOnce(Value) -> Result<Value>) -> Result<bool> {
        let Some(trust) = &mut self.trust else {
            bail!("Неожиданный ключ SSH.")
        };
        trust.confirm(key, ask)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn server_key(id: u8) -> String {
        let mut bytes = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
        bytes.extend([id; 32]);
        format!("ssh-ed25519 {}", STANDARD.encode(bytes))
    }

    #[test]
    fn alias_and_identity_expansion_respect_explicit_fields() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        fs::create_dir(home.join(".ssh")).unwrap();
        fs::write(home.join(".ssh/config"),
            "Host !other *.local\n  HostName=server.example\n  User dev\n  Port 2222\n  IdentityFile \"~/.ssh/key %r %h %p\"\nHost *\n  Port 9999\n").unwrap();
        let mut data =
            json!({"id":"a","host":"dev.local","port":22,"auth":"agent","use_config":false});
        let prefs = Preferences::default();
        let mut route = Route::new(data.clone(), &prefs, home).unwrap();
        let conf = route.config().unwrap();
        assert_eq!(conf["user"], "dev");
        assert_eq!(conf["port"], 2222);
        assert_eq!(conf["host"], "server.example");
        assert_eq!(
            conf["identities"][0],
            json!(home.join(".ssh/key dev server.example 2222"))
        );
        data["port"] = 2223.into();
        data["user"] = "explicit".into();
        let mut route = Route::new(data, &prefs, home).unwrap();
        assert_eq!(route.config().unwrap()["port"], 2223);
        assert_eq!(route.config().unwrap()["user"], "explicit");
        assert!(!matches_host("*.local !private.*", "private.local"));
    }

    #[test]
    fn confirmation_pins_only_the_approved_key() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let site = json!({"id":"a","host":"test.invalid","port":2200,"remember_host":true});
        let prefs = Preferences::default();
        let mut route = Route::new(site.clone(), &prefs, home).unwrap();
        let key = server_key(1);
        assert!(!route.confirm(&key, |_| Ok(Value::Null)).unwrap());
        assert!(!home.join(".config").exists());
        assert!(
            route
                .confirm(&key, |req| {
                    let text = req["text"].as_str().unwrap();
                    assert!(text.contains("SHA256:") && text.contains("[test.invalid]:2200"));
                    Ok(true.into())
                })
                .unwrap()
        );
        let path = home.join(".config/twinscp/known_hosts");
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.starts_with("|1|") && !text.contains("test.invalid"));
        let mut reopened = Route::new(site.clone(), &prefs, home).unwrap();
        assert_eq!(
            reopened.config().unwrap()["trusted"][0],
            key.split_whitespace().nth(1).unwrap()
        );
        fs::write(path, format!("[test.invalid]:2200 {}\n", server_key(2))).unwrap();
        assert!(route.config().is_err());
        assert!(reopened.confirm(&key, |_| Ok(true.into())).is_err());
        let mut strict = site;
        strict["strict"] = true.into();
        let mut strict = Route::new(strict, &prefs, home).unwrap();
        assert!(
            strict
                .confirm(&key, |_| panic!("strict must never prompt"))
                .is_err()
        );
    }

    #[test]
    fn inherited_and_explicit_routes_are_distinct() {
        let home = Path::new(".");
        let prefs:Preferences=serde_json::from_value(json!({"proxy":"HTTP","proxy_host":"localhost","proxy_port":8080,"proxy_password":"runtime"})).unwrap();
        for (kind, expected, password) in [
            ("", "HTTP", "runtime"),
            ("direct", "", ""),
            ("SOCKS4", "SOCKS4", ""),
            ("SOCKS5", "SOCKS5", "specific"),
        ] {
            let session = json!({"id":"test","protocol":"FTPS","port":21,"proxy":kind,"proxy_password":"specific"});
            let mut route = Route::new(session, &prefs, home).unwrap();
            assert_eq!(route.config().unwrap()["proxy"], expected);
            assert_eq!(route.config().unwrap()["proxy_password"], password);
        }
    }
}

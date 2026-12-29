//! Runtime preferences include a transient proxy password. Only the nested
//! public settings are passed to the settings.json writer.
use crate::{
    storage::Settings,
    vault::{self, PROXY, Vault},
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{fmt::Write, path::Path};

#[derive(Default, Deserialize, Serialize)]
pub struct Preferences {
    #[serde(flatten)]
    pub settings: Settings,
    #[serde(default)]
    pub proxy_password: String,
}

impl Settings {
    // Match json.dumps([proxy, host, port, user]), including its spaces,
    // ASCII escaping and surrogate pairs. These strings are existing OS keys.
    fn account(&self) -> Result<String> {
        let quoted = |s: &str| serde_json::to_string(s);
        let text = format!(
            "[{}, {}, {}, {}]",
            quoted(&self.proxy)?,
            quoted(&self.proxy_host)?,
            self.proxy_port,
            quoted(&self.proxy_user)?
        );
        let mut result = String::new();
        for unit in text.encode_utf16() {
            if unit < 127 {
                result.push(char::from(u8::try_from(unit)?));
            } else {
                write!(result, "\\u{unit:04x}")?;
            }
        }
        Ok(result)
    }
}

impl Preferences {
    /// A missing or locked vault must not prevent startup.
    ///
    /// # Errors
    /// Invalid public settings still prevent loading the profile.
    pub fn load(path: &Path, vault: &dyn Vault) -> Result<(Self, String)> {
        let settings = Settings::load(path)?;
        let mut proxy_password = String::new();
        let mut warning = String::new();
        if settings.proxy_remember && matches!(settings.proxy.as_str(), "SOCKS5" | "HTTP") {
            match vault.get(PROXY, &settings.account()?) {
                Ok(Some(value)) => proxy_password = value,
                result => {
                    let reason = result
                        .err()
                        .map_or_else(|| "Пароль не найден.".into(), |e| e.to_string());
                    warning = format!("Введите пароль в настройках прокси.\n{reason}");
                }
            }
        }
        Ok((
            Self {
                settings,
                proxy_password,
            },
            warning,
        ))
    }

    /// # Errors
    /// Rejects inconsistent defaults or an incomplete proxy login.
    pub fn normalize(&mut self) -> Result<()> {
        let s = &mut self.settings;
        let c = &mut s.defaults;
        for value in [
            &mut c.user,
            &mut c.key,
            &mut c.local,
            &mut c.remote,
            &mut s.proxy_host,
            &mut s.proxy_user,
            &mut s.editor,
        ] {
            *value = value.trim().to_owned();
        }
        if c.auth != "key" {
            c.key.clear();
        }
        if c.auth == "agent" {
            c.use_config = true;
        }
        if !matches!(s.proxy.as_str(), "HTTP" | "SOCKS5") {
            self.proxy_password.clear();
            s.proxy_remember = false;
        }
        ensure!(
            self.proxy_password.is_empty() || !s.proxy_user.is_empty(),
            "Для входа по паролю укажите имя пользователя."
        );
        s.validate()
    }

    /// Returns a non-fatal warning if the previous account needs manual cleanup.
    ///
    /// # Errors
    /// A failed keyring write leaves settings.json intact. A failed file write
    /// restores the actual previous value of the destination account.
    pub fn save(&mut self, original: &Self, path: &Path, vault: &dyn Vault) -> Result<String> {
        self.normalize()?;
        let old = &original.settings;
        let s = &self.settings;
        let account = s.account()?;
        let old_account = old.account()?;
        let same = old.proxy_remember && account == old_account;
        ensure!(
            !s.proxy_remember || !self.proxy_password.is_empty() || same,
            "Введите пароль или снимите флажок сохранения."
        );
        let update = s.proxy_remember
            && !self.proxy_password.is_empty()
            && (!same || self.proxy_password != original.proxy_password);
        let change = update.then_some((account.as_str(), Some(self.proxy_password.as_str())));
        vault::commit(vault, PROXY, change, || {
            s.save(path).context("Ошибка сохранения settings.json")
        })?;
        if old.proxy_remember && (!s.proxy_remember || !same) {
            if let Err(e) = vault.delete(PROXY, &old_account) {
                return Ok(format!("Не удалось удалить прежний пароль прокси.\n{e:#}"));
            }
        }
        Ok(String::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn legacy_proxy_key() {
        let s: Settings = serde_json::from_value(serde_json::json!({"proxy":"HTTP", "proxy_host":"тест", "proxy_port":8080, "proxy_user":"a\"🦀"})).unwrap();
        assert_eq!(
            s.account().unwrap(),
            r#"["HTTP", "\u0442\u0435\u0441\u0442", 8080, "a\"\ud83e\udd80"]"#
        );
    }
}

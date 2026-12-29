use super::System;
use anyhow::Result;
use dbus_secret_service::{EncryptionType, SecretService};
use std::collections::HashMap;
use twinscp_core::vault::Vault;

enum Action<'a> {
    Get,
    Set(&'a str),
    Delete,
}

fn access(service: &str, account: &str, action: Action<'_>) -> Result<Option<String>> {
    let bus = SecretService::connect(EncryptionType::Dh)?;
    let collection = bus.get_default_collection()?;
    if collection.is_locked()? {
        collection.unlock()?;
    }
    let mut keys = HashMap::from([("service", service), ("username", account)]);
    if let Some(item) = collection.search_items(keys.clone())?.first() {
        if item.is_locked()? {
            item.unlock()?;
        }
        match action {
            Action::Get => return Ok(Some(std::str::from_utf8(&item.get_secret()?)?.to_owned())),
            Action::Set(text) => item.set_secret(text.as_bytes(), "text/plain")?,
            Action::Delete => item.delete()?,
        }
    } else if let Action::Set(text) = action {
        keys.insert("application", "TwinSCP");
        collection.create_item("TwinSCP", keys, text.as_bytes(), true, "text/plain")?;
    }
    Ok(None)
}

impl Vault for System {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>> {
        access(service, account, Action::Get)
    }
    fn set(&self, service: &str, account: &str, password: &str) -> Result<()> {
        access(service, account, Action::Set(password))?;
        Ok(())
    }
    fn delete(&self, service: &str, account: &str) -> Result<()> {
        access(service, account, Action::Delete)?;
        Ok(())
    }
}

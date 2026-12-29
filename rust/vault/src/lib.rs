//! Native password stores. The account format is shared with Python keyring.
#[derive(Default)]
pub struct System;

#[cfg(target_os = "macos")]
mod keychain;
#[cfg(target_os = "linux")]
mod secret_service;
#[cfg(windows)]
mod wincred;

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl twinscp_core::vault::Vault for System {
    fn get(&self, _: &str, _: &str) -> anyhow::Result<Option<String>> {
        anyhow::bail!("Системное хранилище недоступно.")
    }
    fn set(&self, _: &str, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("Системное хранилище недоступно.")
    }
    fn delete(&self, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("Системное хранилище недоступно.")
    }
}

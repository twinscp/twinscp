//! Opt-in only. Use a disposable service name and synthetic accounts.
#![cfg(any(target_os = "linux", target_os = "macos"))]

use anyhow::{Result, ensure};
use twinscp_core::vault::Vault;
use twinscp_vault::System;

#[test]
#[ignore = "Creates temporary credentials in the system keychain"]
fn isolated_keychain_roundtrip() -> Result<()> {
    let service = format!("twinscp-test-{}", uuid::Uuid::new_v4());
    let result = (|| {
        ensure!(System.get(&service, "one")?.is_none());
        System.set(&service, "one", "первый🦀")?;
        System.set(&service, "второй", "два")?;
        ensure!(System.get(&service, "one")?.as_deref() == Some("первый🦀"));
        System.set(&service, "one", "updated")?;
        ensure!(System.get(&service, "one")?.as_deref() == Some("updated"));
        System.delete(&service, "one")?;
        ensure!(System.get(&service, "one")?.is_none());
        ensure!(System.get(&service, "второй")?.as_deref() == Some("два"));
        Ok(())
    })();
    let first = System.delete(&service, "one");
    System.delete(&service, "второй")?;
    first?;
    result
}

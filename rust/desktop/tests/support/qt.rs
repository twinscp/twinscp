// Link CXX-Qt's initialization objects directly into each executable on MinGW.
#[path = "../../src/bridge.rs"]
#[allow(
    dead_code,
    reason = "test binaries register the complete CXX-Qt module"
)]
mod bridge;

#[path = "../../src/commander.rs"]
mod commander;
#[path = "../../src/preferences.rs"]
mod preferences;
#[path = "../../src/viewer.rs"]
mod viewer;

use serde_json::{Value, json};
use std::{path::PathBuf, sync::OnceLock};

// The UI scenario must never access the user's credentials.
#[derive(Default)]
struct NativeVault;
impl twinscp_core::vault::Vault for NativeVault {
    fn get(&self, _: &str, _: &str) -> anyhow::Result<Option<String>> {
        anyhow::bail!("unexpected read")
    }
    fn set(&self, _: &str, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("unexpected write")
    }
    fn delete(&self, _: &str, _: &str) -> anyhow::Result<()> {
        anyhow::bail!("unexpected deletion")
    }
}

static STORE: OnceLock<PathBuf> = OnceLock::new();
static LOGIN: OnceLock<Value> = OnceLock::new();

fn host(mut request: Value) -> anyhow::Result<Value> {
    Ok(match request["op"].as_str() {
        Some("start") => json!(STORE.get()),
        Some("recall" | "probe") => json!({}),
        Some("settings") => Value::Bool(true),
        Some("cache") => Value::Null,
        Some("login") => {
            let _ = LOGIN.set(request["session"].take());
            Value::Null
        }
        _ => anyhow::bail!("unexpected host request"),
    })
}

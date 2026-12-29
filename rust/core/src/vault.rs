//! The OS adapter lives in twinscp-vault. No file contains the secret values.
use anyhow::{Result, bail};

pub const SESSIONS: &str = "twinscp";
pub const PROXY: &str = "twinscp-proxy";

/// A missing entry is different from a locked or unavailable credential store.
pub trait Vault {
    /// # Errors
    /// Returns an error when the entry cannot be read.
    fn get(&self, service: &str, account: &str) -> Result<Option<String>>;
    /// # Errors
    /// Returns an error when the entry cannot be created or replaced.
    fn set(&self, service: &str, account: &str, password: &str) -> Result<()>;
    /// # Errors
    /// Returns an error when an existing entry cannot be deleted.
    fn delete(&self, service: &str, account: &str) -> Result<()>;
}

fn apply(vault: &dyn Vault, service: &str, id: &str, value: Option<&str>) -> Result<()> {
    match value {
        Some(password) => vault.set(service, id, password),
        None => vault.delete(service, id),
    }
}

/// Keep the old values in this worker until the file replacement succeeds.
/// On failure try every undo operation, even if another one fails.
pub(crate) fn commit<'a>(
    vault: &dyn Vault,
    service: &str,
    updates: impl IntoIterator<Item = (&'a str, Option<&'a str>)>,
    save: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let mut undo = Vec::new();
    let result = (|| {
        for (id, value) in updates {
            let previous = vault.get(service, id)?;
            if previous.as_deref() != value {
                apply(vault, service, id, value)?;
                undo.push((id, previous));
            }
        }
        save()
    })();
    if let Err(error) = result {
        let failures: Vec<_> = undo
            .into_iter()
            .rev()
            .filter_map(|(id, old)| apply(vault, service, id, old.as_deref()).err())
            .map(|e| e.to_string())
            .collect();
        if !failures.is_empty() {
            bail!(
                "{error:#}\nНе удалось восстановить системное хранилище. {}",
                failures.join("\n")
            );
        }
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::HashMap};

    #[derive(Default)]
    struct Mock(RefCell<HashMap<String, String>>);
    impl Vault for Mock {
        fn get(&self, _: &str, id: &str) -> Result<Option<String>> {
            if id == "locked" {
                bail!("locked");
            }
            Ok(self.0.borrow().get(id).cloned())
        }
        fn set(&self, _: &str, id: &str, value: &str) -> Result<()> {
            self.0.borrow_mut().insert(id.into(), value.into());
            Ok(())
        }
        fn delete(&self, _: &str, id: &str) -> Result<()> {
            self.0.borrow_mut().remove(id);
            Ok(())
        }
    }

    #[test]
    fn undo_partial_deletion_and_file_errors() {
        let mock = Mock::default();
        mock.set(SESSIONS, "a", "old").unwrap();
        assert!(
            commit(&mock, SESSIONS, [("a", None), ("locked", None)], || panic!(
                "cannot save"
            ))
            .is_err()
        );
        assert_eq!(mock.get(SESSIONS, "a").unwrap().as_deref(), Some("old"));
        assert!(
            commit(
                &mock,
                SESSIONS,
                [("a", Some("new")), ("b", Some("temp"))],
                || bail!("disk")
            )
            .is_err()
        );
        assert_eq!(mock.get(SESSIONS, "a").unwrap().as_deref(), Some("old"));
        assert_eq!(mock.get(SESSIONS, "b").unwrap(), None);
    }
}

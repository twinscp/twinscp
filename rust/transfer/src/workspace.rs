//! Private per-tab editing directories. Only successfully synchronized
//! copies get the same expiration markers as in the original client.
use anyhow::{Result, ensure};
use std::{
    env, fs, io,
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use tempfile::{Builder, TempDir};

fn base() -> Result<PathBuf> {
    let path = env::temp_dir().join("twinscp");
    #[cfg(unix)]
    let created = {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(&path)
    };
    #[cfg(not(unix))]
    let created = fs::create_dir(&path);
    if let Err(e) = created
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e.into());
    }
    let meta = path.symlink_metadata()?;
    ensure!(
        meta.is_dir(),
        "Недоступный временный каталог: {}",
        path.display()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            meta.uid() == rustix::process::getuid().as_raw() && meta.mode() & 0o022 == 0,
            "Небезопасный временный каталог: {}",
            path.display()
        );
    }
    Ok(path)
}

pub fn temporary(prefix: &str) -> Result<TempDir> {
    Ok(Builder::new().prefix(prefix).tempdir_in(base()?)?)
}

pub fn mark(root: &Path, child: Option<&Path>, days: u16) -> io::Result<()> {
    let target = child.unwrap_or(root);
    if days == 0 && fs::remove_dir_all(target).is_ok() {
        return Ok(());
    }
    let name = match child.and_then(Path::file_name) {
        Some(id) => format!(".synced-{}", id.to_string_lossy()),
        None => ".synced".into(),
    };
    fs::File::create_new(root.join(name))?;
    Ok(())
}

fn expired(path: &Path, cutoff: SystemTime) -> bool {
    path.symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|d| d <= cutoff))
}

fn clean(base: &Path, cutoff: SystemTime) -> io::Result<()> {
    for entry in fs::read_dir(base)?.flatten() {
        if !entry.file_name().to_string_lossy().starts_with("edit-")
            || !entry.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let root = entry.path();
        if expired(&root.join(".synced"), cutoff) {
            let _ = fs::remove_dir_all(root);
            continue;
        }
        let Ok(children) = fs::read_dir(&root) else {
            continue;
        };
        for child in children
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        {
            let mark = root.join(format!(".synced-{}", child.file_name().to_string_lossy()));
            if expired(&mark, cutoff) && fs::remove_dir_all(child.path()).is_ok() {
                let _ = fs::remove_file(mark);
            }
        }
    }
    Ok(())
}

/// Best effort. An editor may still have the file open on Windows.
pub fn expire_copies(days: u16) {
    if let Ok(base) = base() {
        let _ = clean(
            &base,
            SystemTime::now() - Duration::from_secs(u64::from(days) * 86400),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_synced_copies_expire() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("edit-example");
        let synced = root.join("sent");
        let dirty = root.join("dirty");
        fs::create_dir_all(&synced)?;
        fs::create_dir(&dirty)?;
        mark(&root, Some(&synced), 1)?;
        clean(temp.path(), SystemTime::UNIX_EPOCH)?;
        assert!(synced.exists());
        clean(temp.path(), SystemTime::now() + Duration::from_secs(1))?;
        assert!(!synced.exists());
        assert!(dirty.is_dir());
        Ok(())
    }
}

//! `WinVaultKeyring` can use the service itself or "account@service".
//! Never move another account or enumerate the user's credentials.
#![allow(unsafe_code, reason = "Windows Credential Manager ABI")]
use super::System;
use anyhow::{Context, Result, ensure};
use std::ptr::NonNull;
use twinscp_core::vault::Vault;
use windows::{
    Win32::{
        Foundation::ERROR_NOT_FOUND,
        Security::Credentials::{
            CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_ENTERPRISE, CRED_TYPE_GENERIC, CREDENTIALW,
            CredDeleteW, CredFree, CredReadW, CredWriteW,
        },
    },
    core::{HSTRING, PWSTR},
};
use zeroize::Zeroizing;

/// Own exactly one block allocated by `CredReadW`, including its embedded pointers.
struct Record(NonNull<CREDENTIALW>);

impl Drop for Record {
    fn drop(&mut self) {
        // SAFETY: this non-cloneable record owns the successful CredReadW result.
        unsafe { CredFree(self.0.as_ptr().cast()) }
    }
}

impl Record {
    fn read(target: &str) -> Result<Option<Self>> {
        ensure!(!target.contains('\0'), "Недопустимое имя записи");
        let target = HSTRING::from(target);
        let mut ptr = std::ptr::null_mut();
        // SAFETY: target is terminated and ptr is a writable out parameter.
        match unsafe { CredReadW(&target, CRED_TYPE_GENERIC, None, &raw mut ptr) } {
            Err(e) if e.code() == ERROR_NOT_FOUND.to_hresult() => Ok(None),
            Err(e) => Err(e.into()),
            Ok(()) => Ok(Some(Self(
                NonNull::new(ptr).context("Пустая запись хранилища")?,
            ))),
        }
    }

    fn data(&self) -> &CREDENTIALW {
        // SAFETY: the allocation lives until drop and no mutable alias escapes.
        unsafe { self.0.as_ref() }
    }

    fn matches(&self, account: &str) -> bool {
        let name = self.data().UserName;
        // SAFETY: UserName is an optional NUL-terminated string inside the block.
        !name.is_null()
            && unsafe { name.as_wide() }
                .iter()
                .copied()
                .eq(account.encode_utf16())
    }

    fn password(&self) -> Result<String> {
        let data = self.data();
        let size = data.CredentialBlobSize;
        if size == 0 {
            return Ok(String::new());
        }
        ensure!(
            size <= CRED_MAX_CREDENTIAL_BLOB_SIZE && !data.CredentialBlob.is_null(),
            "Повреждена запись системного хранилища"
        );
        // SAFETY: Windows returns this many bytes in our live allocation.
        // The blob need not be aligned for u16 or NUL-terminated.
        let bytes = unsafe { std::slice::from_raw_parts(data.CredentialBlob, size as usize) };
        if bytes.len().is_multiple_of(2) {
            let units = Zeroizing::new(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .copied()
                    .map(u16::from_le_bytes)
                    .collect::<Vec<_>>(),
            );
            if let Ok(value) = String::from_utf16(units.strip_prefix(&[0xfeff]).unwrap_or(&units)) {
                return Ok(value);
            }
        }
        Ok(std::str::from_utf8(bytes)
            .context("Неизвестная кодировка пароля")?
            .to_owned())
    }
}

fn write(target: &str, account: &str, value: &str) -> Result<()> {
    ensure!(
        !account.is_empty() && !account.contains('\0') && !target.contains('\0'),
        "Недопустимое имя записи"
    );
    let mut name: Vec<_> = account.encode_utf16().chain([0]).collect();
    let mut key: Vec<_> = target.encode_utf16().chain([0]).collect();
    let mut bytes = Zeroizing::new(
        value
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>(),
    );
    let len = u32::try_from(bytes.len())?;
    ensure!(
        len <= CRED_MAX_CREDENTIAL_BLOB_SIZE,
        "Пароль слишком длинный для системного хранилища."
    );
    let input = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(key.as_mut_ptr()),
        UserName: PWSTR(name.as_mut_ptr()),
        CredentialBlob: bytes.as_mut_ptr(),
        CredentialBlobSize: len,
        Persist: CRED_PERSIST_ENTERPRISE,
        ..CREDENTIALW::default()
    };
    // SAFETY: all buffers are owned by this frame for the synchronous call.
    unsafe { CredWriteW(&raw const input, 0) }?;
    Ok(())
}

impl Vault for System {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>> {
        for target in [service, &format!("{account}@{service}")] {
            if let Some(record) = Record::read(target)?.filter(|r| r.matches(account)) {
                return Ok(Some(record.password()?));
            }
        }
        Ok(None)
    }

    fn set(&self, service: &str, account: &str, password: &str) -> Result<()> {
        if Record::read(service)?.is_some_and(|r| r.matches(account)) {
            return write(service, account, password);
        }
        let target = format!("{account}@{service}");
        ensure!(
            Record::read(&target)?.is_none_or(|r| r.matches(account)),
            "Имя записи уже занято."
        );
        write(&target, account, password)
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        // Delete a stale compound copy before deleting the primary entry.
        for target in [&*format!("{account}@{service}"), service] {
            if Record::read(target)?.is_some_and(|r| r.matches(account)) {
                let key = HSTRING::from(target);
                // SAFETY: the target has just been validated and is NUL-terminated.
                if let Err(e) = unsafe { CredDeleteW(&key, CRED_TYPE_GENERIC, None) }
                    && e.code() != ERROR_NOT_FOUND.to_hresult()
                {
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Creates only random test entries in Windows Credential Manager"]
    fn isolated_windows_roundtrip() -> Result<()> {
        let service = format!("twinscp-test-{}", uuid::Uuid::new_v4());
        let other = "второй";
        let result = (|| {
            write(&service, "one", "первый🦀")?;
            write(&format!("one@{service}"), "one", "stale")?;
            ensure!(System.get(&service, "one")?.as_deref() == Some("первый🦀"));
            System.set(&service, other, "два")?;
            System.set(&service, "one", "updated")?;
            ensure!(System.get(&service, "one")?.as_deref() == Some("updated"));
            System.delete(&service, "one")?;
            ensure!(System.get(&service, "one")?.is_none());
            ensure!(System.get(&service, other)?.as_deref() == Some("два"));
            Ok(())
        })();
        System.delete(&service, "one")?;
        System.delete(&service, other)?;
        ensure!(System.get(&service, other)?.is_none());
        result
    }
}

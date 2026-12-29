use super::System;
use anyhow::Result;
use security_framework::passwords::{
    delete_generic_password, get_generic_password, set_generic_password,
};
use twinscp_core::vault::Vault;

const ITEM_NOT_FOUND: i32 = -25300;

impl Vault for System {
    fn get(&self, service: &str, account: &str) -> Result<Option<String>> {
        match get_generic_password(service, account) {
            Ok(data) => Ok(Some(std::str::from_utf8(&data)?.to_owned())),
            Err(error) if error.code() == ITEM_NOT_FOUND => Ok(None),
            Err(error) => Err(error.into()),
        }
    }

    fn set(&self, service: &str, account: &str, password: &str) -> Result<()> {
        Ok(set_generic_password(service, account, password.as_bytes())?)
    }

    fn delete(&self, service: &str, account: &str) -> Result<()> {
        match delete_generic_password(service, account) {
            Err(error) if error.code() != ITEM_NOT_FOUND => Err(error.into()),
            _ => Ok(()),
        }
    }
}

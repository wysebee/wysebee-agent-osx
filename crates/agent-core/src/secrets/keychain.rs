//! The login keychain: generic passwords, service [`KEYCHAIN_SERVICE`] — the link's secret
//! (account [`super::keychain_account`]) and each REST API token (account
//! [`super::vault_prefix`], a space, the credential's id). An item this app makes is readable by this
//! app (its code signature) alone; any other program asks the person first. **Not exercised by the tests** (they must not touch the real
//! one), so this file is the only one outside the 100% line rule (`scripts/check.sh`).
//! Keep it this small.

use super::{SecretStore, VaultSecrets, KEYCHAIN_SERVICE};
use security_framework::passwords::{delete_generic_password, get_generic_password, set_generic_password};

/// `errSecItemNotFound`.
const NOT_FOUND: i32 = -25300;

pub struct Keychain {
    pub account: String,
}

fn get(account: &str) -> Result<Option<String>, String> {
    match get_generic_password(KEYCHAIN_SERVICE, account) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| "The Keychain item could not be read.".to_string()),
        Err(e) if e.code() == NOT_FOUND => Ok(None),
        Err(e) => Err(format!("The Keychain could not be read: {e}")),
    }
}

fn set(account: &str, secret: &str) -> Result<(), String> {
    set_generic_password(KEYCHAIN_SERVICE, account, secret.as_bytes()).map_err(|e| format!("The Keychain could not be written: {e}"))
}

fn delete(account: &str) -> Result<(), String> {
    match delete_generic_password(KEYCHAIN_SERVICE, account) {
        Ok(()) => Ok(()),
        Err(e) if e.code() == NOT_FOUND => Ok(()),
        Err(e) => Err(format!("The Keychain could not be changed: {e}")),
    }
}

impl SecretStore for Keychain {
    fn get(&self) -> Result<Option<String>, String> {
        get(&self.account)
    }

    fn set(&self, secret: &str) -> Result<(), String> {
        set(&self.account, secret)
    }

    fn delete(&self) -> Result<(), String> {
        delete(&self.account)
    }
}

/// The REST API tools' tokens: one item per base URL.
pub struct KeychainVault {
    /// [`super::vault_prefix`].
    pub prefix: String,
}

impl VaultSecrets for KeychainVault {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        get(&format!("{} {name}", self.prefix))
    }

    fn set(&self, name: &str, token: &str) -> Result<(), String> {
        set(&format!("{} {name}", self.prefix), token)
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        delete(&format!("{} {name}", self.prefix))
    }
}

use std::sync::{Mutex, Once};

use keyring::Entry;

use crate::backend::SecretBackend;
use crate::error::SecretStoreError;
use crate::store::GitHubSecretStore;

/// Keyring service name (application identifier from `src-tauri/tauri.conf.json`).
pub const KEYRING_SERVICE_NAME: &str = "io.github.ikmiuq.githubdesktopwidget";

/// Native OS secret store backend powered by `keyring`.
///
/// Compiles only with the native stores enabled: macOS Keychain Services,
/// Windows Credential Manager, and Linux Secret Service. Explicit builder
/// selection below guarantees the platform mock store cannot be used in a
/// release build.
///
/// All operations are synchronous/blocking and serialized with a mutex because
/// Secret Service/Credential Manager access from multiple threads is not
/// recommended. Call them from a dedicated blocking worker, not the UI thread.
#[derive(Debug)]
pub struct KeyringBackend {
    lock: Mutex<()>,
}

impl KeyringBackend {
    pub fn new() -> Self {
        ensure_native_credential_builder();
        Self {
            lock: Mutex::new(()),
        }
    }
}

impl Default for KeyringBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretBackend for KeyringBackend {
    fn store_raw(&self, account: &str, payload: &[u8]) -> Result<(), SecretStoreError> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = Entry::new(KEYRING_SERVICE_NAME, account).map_err(map_keyring_error)?;
        entry.set_secret(payload).map_err(map_keyring_error)
    }

    fn load_raw(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = Entry::new(KEYRING_SERVICE_NAME, account).map_err(map_keyring_error)?;
        match entry.get_secret() {
            Ok(secret) => Ok(Some(secret)),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(error) => Err(map_keyring_error(error)),
        }
    }

    fn delete_raw(&self, account: &str) -> Result<(), SecretStoreError> {
        let _guard = self
            .lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let entry = Entry::new(KEYRING_SERVICE_NAME, account).map_err(map_keyring_error)?;
        match entry.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(error) => Err(map_keyring_error(error)),
        }
    }
}

impl GitHubSecretStore<KeyringBackend> {
    /// Create the native, OS-backed credential store.
    pub fn native() -> Self {
        Self::new(KeyringBackend::new())
    }
}

/// Native credential store type alias used by the application.
pub type KeyringSecretStore = GitHubSecretStore<KeyringBackend>;

/// Install the platform-native credential builder exactly once.
///
/// The module paths are compiled only when the corresponding keyring native
/// feature is enabled by Cargo.toml, so a build without native stores fails at
/// compile time instead of silently falling back to the mock store.
fn ensure_native_credential_builder() {
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        #[cfg(target_os = "macos")]
        let builder = keyring::macos::default_credential_builder();
        #[cfg(target_os = "windows")]
        let builder = keyring::windows::default_credential_builder();
        #[cfg(target_os = "linux")]
        let builder = keyring::secret_service::default_credential_builder();
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        compile_error!("Secure credential storage is supported only on macOS, Windows, and Linux");

        keyring::set_default_credential_builder(builder);
    });
}

pub(crate) fn map_keyring_error(error: keyring::Error) -> SecretStoreError {
    use keyring::Error;

    match error {
        Error::NoEntry => SecretStoreError::NotFound,
        Error::NoStorageAccess(_) => SecretStoreError::AccessDenied,
        Error::PlatformFailure(_) => SecretStoreError::PlatformFailure,
        Error::BadEncoding(_) => SecretStoreError::InvalidStoredData,
        Error::TooLong(_, _) | Error::Invalid(_, _) | Error::Ambiguous(_) => {
            SecretStoreError::PlatformFailure
        }
        _ => SecretStoreError::PlatformFailure,
    }
}

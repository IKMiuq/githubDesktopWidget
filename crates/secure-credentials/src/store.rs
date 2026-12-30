use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::backend::SecretBackend;
use crate::credentials::GitHubCredentials;
use crate::error::SecretStoreError;

/// Schema version of the single credential record stored in the OS secret store.
pub const CREDENTIALS_SCHEMA_VERSION: u32 = 1;

/// High-level operations implemented by the secure credential store.
pub trait SecretStore: Send + Sync {
    /// Validate and store (or atomically replace) the credential record for its
    /// account as a single versioned keyring entry.
    fn store(&self, credentials: &GitHubCredentials) -> Result<(), SecretStoreError>;

    /// Load the credential record for `account_id` (GitHub numeric user id).
    ///
    /// Returns `Ok(None)` when no record exists. A record that is malformed,
    /// belongs to another account, or uses an unsupported schema version is an
    /// error rather than silent data loss.
    fn load(&self, account_id: u64) -> Result<Option<GitHubCredentials>, SecretStoreError>;

    /// Delete the credential record for `account_id` (used by Disconnect).
    ///
    /// Deleting a missing record succeeds so logout/disconnect is idempotent.
    fn delete(&self, account_id: u64) -> Result<(), SecretStoreError>;
}

/// Secure store for GitHub credentials backed by any [`SecretBackend`].
pub struct GitHubSecretStore<B: SecretBackend> {
    backend: B,
}

impl<B: SecretBackend> GitHubSecretStore<B> {
    pub fn new(backend: B) -> Self {
        Self { backend }
    }

    /// Borrow the underlying backend (for diagnostics in tests).
    pub fn backend(&self) -> &B {
        &self.backend
    }
}

impl<B: SecretBackend> SecretStore for GitHubSecretStore<B> {
    fn store(&self, credentials: &GitHubCredentials) -> Result<(), SecretStoreError> {
        credentials.validate()?;
        let account = account_key(credentials.account_id());
        let record = StoredCredentialsRefV1 {
            v: CREDENTIALS_SCHEMA_VERSION,
            access_token: credentials.access_token(),
            refresh_token: credentials.refresh_token(),
            expires_at: credentials.expires_at(),
            refresh_expires_at: credentials.refresh_expires_at(),
            account_id: credentials.account_id(),
        };
        let payload = Zeroizing::new(
            serde_json::to_string(&record).map_err(|_| SecretStoreError::SerializationFailure)?,
        );
        self.backend.store_raw(&account, payload.as_bytes())
    }

    fn load(&self, account_id: u64) -> Result<Option<GitHubCredentials>, SecretStoreError> {
        validate_account_id(account_id)?;
        let account = account_key(account_id);
        let Some(raw) = self.backend.load_raw(&account)? else {
            return Ok(None);
        };
        let raw = Zeroizing::new(raw);
        decode_credentials(&raw, account_id)
    }

    fn delete(&self, account_id: u64) -> Result<(), SecretStoreError> {
        validate_account_id(account_id)?;
        let account = account_key(account_id);
        self.backend.delete_raw(&account)
    }
}

fn validate_account_id(account_id: u64) -> Result<(), SecretStoreError> {
    if account_id == 0 {
        return Err(SecretStoreError::InvalidCredentials(
            "GitHub user id must be positive",
        ));
    }
    Ok(())
}

/// Keyring account key: the GitHub numeric user id as a decimal string.
pub fn account_key(account_id: u64) -> String {
    account_id.to_string()
}

#[derive(Serialize)]
struct StoredCredentialsRefV1<'a> {
    v: u32,
    access_token: &'a str,
    refresh_token: Option<&'a str>,
    expires_at: Option<u64>,
    refresh_expires_at: Option<u64>,
    account_id: u64,
}

#[derive(Deserialize)]
struct SchemaVersionProbe {
    v: u32,
}

#[derive(Deserialize)]
struct StoredCredentialsV1 {
    v: u32,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: Option<u64>,
    refresh_expires_at: Option<u64>,
    account_id: u64,
}

impl Drop for StoredCredentialsV1 {
    fn drop(&mut self) {
        use zeroize::Zeroize;
        self.access_token.zeroize();
        if let Some(refresh_token) = self.refresh_token.as_mut() {
            refresh_token.zeroize();
        }
    }
}

fn decode_credentials(
    raw: &[u8],
    expected_account_id: u64,
) -> Result<Option<GitHubCredentials>, SecretStoreError> {
    let probe: SchemaVersionProbe =
        serde_json::from_slice(raw).map_err(|_| SecretStoreError::InvalidStoredData)?;
    if probe.v != CREDENTIALS_SCHEMA_VERSION {
        return Err(SecretStoreError::UnsupportedVersion(probe.v));
    }

    let mut record: StoredCredentialsV1 =
        serde_json::from_slice(raw).map_err(|_| SecretStoreError::InvalidStoredData)?;
    if record.v != CREDENTIALS_SCHEMA_VERSION {
        return Err(SecretStoreError::UnsupportedVersion(record.v));
    }
    if record.account_id != expected_account_id {
        return Err(SecretStoreError::AccountMismatch);
    }

    let access_token = std::mem::take(&mut record.access_token);
    let refresh_token = record.refresh_token.take();
    let credentials = GitHubCredentials::new(
        record.account_id,
        access_token,
        refresh_token,
        record.expires_at,
        record.refresh_expires_at,
    )
    .map_err(|_| SecretStoreError::InvalidStoredData)?;
    Ok(Some(credentials))
}

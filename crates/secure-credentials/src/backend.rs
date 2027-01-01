use crate::error::SecretStoreError;

/// Low-level key-value backend for the OS secret store.
///
/// Implementations store one opaque record per account key. The native
/// implementation is [`crate::KeyringBackend`]; unit tests use in-memory mocks.
pub trait SecretBackend: Send + Sync {
    /// Store or replace the opaque record for `account`.
    fn store_raw(&self, account: &str, payload: &[u8]) -> Result<(), SecretStoreError>;

    /// Load the opaque record for `account`, or `Ok(None)` when it is absent.
    fn load_raw(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError>;

    /// Delete the record for `account`. Deleting a missing record is a no-op.
    fn delete_raw(&self, account: &str) -> Result<(), SecretStoreError>;
}

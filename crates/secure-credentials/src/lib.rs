//! Secure OS-backed storage for GitHub App user credentials.
//!
//! One versioned JSON record per account is kept in the operating system
//! secret store (macOS Keychain Services, Windows Credential Manager, Linux
//! Secret Service), keyed by the app identifier and the GitHub numeric user id.
//! There is no plaintext fallback, and tokens are never serialized into config,
//! UI state, the SQLite cache, logs, diagnostics, or frontend IPC DTOs.
//!
//! The module is implemented per ADR-001 (`docs/architecture/ADR-001-MVP.md`,
//! section 6) and PRD FR-AUTH-3, FR-STORE-2, SEC-3, SEC-4, AC-AUTH-3,
//! AC-OS-5, AC-SEC-6. See `docs/security/secret-store.md` for the full contract,
//! platform notes, and manual QA checks.

#![forbid(unsafe_code)]

mod backend;
mod credentials;
mod error;
mod keyring_backend;
mod store;

pub use backend::SecretBackend;
pub use credentials::GitHubCredentials;
pub use error::SecretStoreError;
pub use keyring_backend::{KeyringBackend, KeyringSecretStore, KEYRING_SERVICE_NAME};
pub use store::{account_key, GitHubSecretStore, SecretStore, CREDENTIALS_SCHEMA_VERSION};

#[cfg(test)]
mod tests;

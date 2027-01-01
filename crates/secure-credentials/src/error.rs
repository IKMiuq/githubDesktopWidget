use std::fmt;

/// Stable error type returned by the secure credential store.
///
/// No variant carries secret material. `Display` and `Debug` output is safe to
/// log and to map to a localized IPC error such as `keychain_unavailable`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SecretStoreError {
    /// No credential record exists for the requested account.
    ///
    /// High-level `load` returns `Ok(None)` and `delete` is idempotent, so this
    /// variant is only produced by low-level error mapping.
    NotFound,
    /// The OS secret store is unavailable (for example Linux Secret Service is
    /// not running or the platform is unsupported). There is no plaintext
    /// fallback.
    Unavailable,
    /// Access to the OS secret store was denied, cancelled, or the store is
    /// locked.
    AccessDenied,
    /// The OS secret store failed for another platform-specific reason.
    PlatformFailure,
    /// The stored record is malformed, fails validation, or cannot be decoded.
    InvalidStoredData,
    /// The stored record uses a schema version that this build cannot read.
    UnsupportedVersion(u32),
    /// The stored record belongs to a different account than the key used to
    /// look it up.
    AccountMismatch,
    /// Credentials failed validation before being stored or used.
    InvalidCredentials(&'static str),
    /// Credentials could not be serialized for secure storage.
    SerializationFailure,
}

impl SecretStoreError {
    /// Stable machine-readable code for mapping to IPC/UI errors.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound => "secret_store_not_found",
            Self::Unavailable => "secret_store_unavailable",
            Self::AccessDenied => "secret_store_access_denied",
            Self::PlatformFailure => "secret_store_platform_failure",
            Self::InvalidStoredData => "secret_store_invalid_data",
            Self::UnsupportedVersion(_) => "secret_store_unsupported_version",
            Self::AccountMismatch => "secret_store_account_mismatch",
            Self::InvalidCredentials(_) => "secret_store_invalid_credentials",
            Self::SerializationFailure => "secret_store_serialization_failure",
        }
    }

    /// Whether the error means the OS keychain/secret store could not be used.
    ///
    /// The IPC layer maps this to `keychain_unavailable`; the app must show a
    /// clear error and must not fall back to plaintext storage.
    pub fn is_keychain_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Unavailable | Self::AccessDenied | Self::PlatformFailure
        )
    }
}

impl fmt::Display for SecretStoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => {
                f.write_str("GitHub credentials were not found in the OS secret store.")
            }
            Self::Unavailable => f.write_str(
                "The OS secret store is unavailable. Ensure the system keychain or Secret Service is running and unlocked; credentials were not stored in plaintext.",
            ),
            Self::AccessDenied => f.write_str(
                "Access to the OS secret store was denied or the store is locked.",
            ),
            Self::PlatformFailure => {
                f.write_str("The OS secret store reported a platform error.")
            }
            Self::InvalidStoredData => {
                f.write_str("Stored GitHub credentials are malformed or unreadable.")
            }
            Self::UnsupportedVersion(version) => write!(
                f,
                "Stored GitHub credentials use unsupported schema version {version}."
            ),
            Self::AccountMismatch => {
                f.write_str("Stored GitHub credentials do not match the requested account.")
            }
            Self::InvalidCredentials(reason) => {
                write!(f, "Invalid GitHub credentials: {reason}.")
            }
            Self::SerializationFailure => {
                f.write_str("Could not encode GitHub credentials for secure storage.")
            }
        }
    }
}

impl std::error::Error for SecretStoreError {}

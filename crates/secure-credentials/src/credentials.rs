use std::fmt;

use zeroize::Zeroize;

use crate::error::SecretStoreError;

/// GitHub App user credentials for one account.
///
/// Access and refresh tokens are private, redacted from `Debug`, and zeroized
/// when the value is dropped. The type deliberately does not implement
/// `Serialize`/`Deserialize`, so credentials cannot be accidentally included in
/// config, UI state, cache exports, or frontend IPC DTOs.
pub struct GitHubCredentials {
    account_id: u64,
    access_token: String,
    refresh_token: Option<String>,
    expires_at: Option<u64>,
    refresh_expires_at: Option<u64>,
}

impl GitHubCredentials {
    /// Create a validated credential record for the stable numeric GitHub user
    /// id (`account_id`).
    ///
    /// `expires_at` and `refresh_expires_at` are Unix timestamps in seconds.
    pub fn new(
        account_id: u64,
        access_token: impl Into<String>,
        refresh_token: Option<String>,
        expires_at: Option<u64>,
        refresh_expires_at: Option<u64>,
    ) -> Result<Self, SecretStoreError> {
        let credentials = Self {
            account_id,
            access_token: access_token.into(),
            refresh_token,
            expires_at,
            refresh_expires_at,
        };
        credentials.validate()?;
        Ok(credentials)
    }

    /// Stable numeric GitHub user id; also the keyring account key.
    pub fn account_id(&self) -> u64 {
        self.account_id
    }

    /// Access token. Never log or persist this value outside the OS secret store.
    pub fn access_token(&self) -> &str {
        &self.access_token
    }

    /// Optional refresh token. Never log or persist this value outside the OS
    /// secret store.
    pub fn refresh_token(&self) -> Option<&str> {
        self.refresh_token.as_deref()
    }

    /// Access token expiry as a Unix timestamp in seconds.
    pub fn expires_at(&self) -> Option<u64> {
        self.expires_at
    }

    /// Refresh token expiry as a Unix timestamp in seconds.
    pub fn refresh_expires_at(&self) -> Option<u64> {
        self.refresh_expires_at
    }

    /// Whether the access token is expired at the supplied Unix timestamp.
    pub fn is_access_expired_at(&self, now_unix_secs: u64) -> bool {
        self.expires_at
            .is_some_and(|expires_at| now_unix_secs >= expires_at)
    }

    pub(crate) fn validate(&self) -> Result<(), SecretStoreError> {
        if self.account_id == 0 {
            return Err(SecretStoreError::InvalidCredentials(
                "GitHub user id must be positive",
            ));
        }
        if self.access_token.is_empty() {
            return Err(SecretStoreError::InvalidCredentials(
                "access token must not be empty",
            ));
        }
        if self.access_token.chars().any(char::is_control) {
            return Err(SecretStoreError::InvalidCredentials(
                "access token must not contain control characters",
            ));
        }
        if let Some(refresh_token) = &self.refresh_token {
            if refresh_token.is_empty() {
                return Err(SecretStoreError::InvalidCredentials(
                    "refresh token must not be empty",
                ));
            }
            if refresh_token.chars().any(char::is_control) {
                return Err(SecretStoreError::InvalidCredentials(
                    "refresh token must not contain control characters",
                ));
            }
        }
        Ok(())
    }
}

impl fmt::Debug for GitHubCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubCredentials")
            .field("account_id", &self.account_id)
            .field("access_token", &"[REDACTED]")
            .field(
                "refresh_token",
                &self.refresh_token.as_ref().map(|_| "[REDACTED]"),
            )
            .field("expires_at", &self.expires_at)
            .field("refresh_expires_at", &self.refresh_expires_at)
            .finish()
    }
}

impl Drop for GitHubCredentials {
    fn drop(&mut self) {
        self.access_token.zeroize();
        if let Some(refresh_token) = self.refresh_token.as_mut() {
            refresh_token.zeroize();
        }
    }
}

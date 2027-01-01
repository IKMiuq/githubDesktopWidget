//! Access-token boundary for the API client.
//!
//! This crate does **not** implement Device Flow, refresh, OAuth or token
//! storage (those belong to Vikunja #12/#13). It only accepts an already
//! issued bearer token from a [`TokenProvider`]. The token is wrapped in
//! [`SecretString`] so `Debug`/`Display` never expose it, and it is zeroized
//! when dropped.

use std::fmt;

use zeroize::Zeroize;

/// A secret bearer token that is redacted in `Debug`/`Display` output.
#[derive(Clone)]
pub struct SecretString(String);

impl SecretString {
    /// Wrap a token value. Empty values are allowed but should be avoided by
    /// providers (return `None` instead).
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// Expose the secret to internal transport plumbing only.
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }

    /// Returns `true` when the secret has no characters.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl fmt::Debug for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretString([REDACTED])")
    }
}

impl fmt::Display for SecretString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("[REDACTED]")
    }
}

impl Drop for SecretString {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

/// Supplies the GitHub App user access token for outgoing requests.
///
/// Implementations are expected to read the token from the OS keychain
/// (#12/#13), never from a config file or environment variable in release
/// builds. Device Flow and refresh are intentionally out of scope here.
pub trait TokenProvider: Send + Sync {
    /// Return the current token, or `None` for anonymous/public-only requests.
    fn token(&self) -> Option<SecretString>;

    /// Stable, non-secret identifier of the account/cache namespace. Used in
    /// ETag cache keys so validators from different accounts never collide.
    fn cache_namespace(&self) -> &str {
        "default"
    }
}

/// A token provider backed by a fixed token (tests, local callers, #13 glue).
pub struct StaticTokenProvider {
    token: Option<SecretString>,
    namespace: String,
}

impl StaticTokenProvider {
    /// Provider that sends `Authorization: Bearer <token>`.
    pub fn bearer(token: impl Into<String>) -> Self {
        Self {
            token: Some(SecretString::new(token)),
            namespace: "default".to_string(),
        }
    }

    /// Provider that sends no `Authorization` header (public read only).
    pub fn anonymous() -> Self {
        Self {
            token: None,
            namespace: "anonymous".to_string(),
        }
    }

    /// Use a non-secret account namespace for the ETag validator cache.
    pub fn with_namespace(mut self, namespace: impl Into<String>) -> Self {
        self.namespace = namespace.into();
        self
    }
}

impl TokenProvider for StaticTokenProvider {
    fn token(&self) -> Option<SecretString> {
        self.token.clone()
    }

    fn cache_namespace(&self) -> &str {
        &self.namespace
    }
}

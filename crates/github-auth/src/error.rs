//! Typed, redacted errors for the auth service.
//!
//! No variant carries access tokens, refresh tokens or device codes. Messages
//! are sanitized/truncated before they reach `Display`/`Debug`.

use std::fmt;

use github_api_client::ErrorKind;
use secure_credentials::SecretStoreError;

/// Stable classification of an auth failure (safe for status/log mapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AuthErrorKind {
    /// Request or polling was cancelled by the user / shutdown.
    Cancelled,
    /// Another Device Flow or poll operation is already in progress.
    InProgress,
    /// No active Device Flow exists for `poll`.
    NoActiveFlow,
    /// Invalid public configuration (for example missing `client_id`).
    InvalidConfiguration,
    /// Malformed/unexpected OAuth or API response.
    InvalidResponse,
    /// `expired_token`: the device code/user code expired.
    ExpiredToken,
    /// `access_denied`: the user denied authorization.
    AccessDenied,
    /// `device_flow_disabled`: Device Flow is disabled in the GitHub App.
    DeviceFlowDisabled,
    /// `incorrect_client_credentials`: wrong public Client ID/configuration.
    InvalidClientCredentials,
    /// `incorrect_device_code` / `bad_verification_code`.
    InvalidDeviceCode,
    /// `unsupported_grant_type`.
    UnsupportedGrantType,
    /// Any other OAuth error code returned by GitHub.
    OAuthError,
    /// The OAuth endpoint returned 404 (likely wrong endpoint/base URL).
    EndpointNotFound,
    /// Re-authentication is required (revoked/expired credentials).
    ReauthRequired,
    /// No account is connected/restored yet.
    NotAuthenticated,
    /// Transient network failure after bounded retries.
    Network,
    /// Transient timeout after bounded retries.
    Timeout,
    /// Server-side 5xx/429 failure after bounded retries.
    Server,
    /// `GET /user` verification failed.
    UserVerificationFailed,
    /// OS secret store is unavailable/locked/denied (no plaintext fallback).
    KeychainUnavailable,
    /// The OS secret store rejected the operation for a non-availability reason.
    SecretStoreFailure,
    /// Internal invariant/blocking-task failure.
    Internal,
}

impl AuthErrorKind {
    /// Stable machine-readable code for status/IPC mapping.
    pub fn code(self) -> &'static str {
        match self {
            Self::Cancelled => "auth_cancelled",
            Self::InProgress => "auth_in_progress",
            Self::NoActiveFlow => "auth_no_active_flow",
            Self::InvalidConfiguration => "auth_invalid_configuration",
            Self::InvalidResponse => "auth_invalid_response",
            Self::ExpiredToken => "auth_expired_token",
            Self::AccessDenied => "auth_access_denied",
            Self::DeviceFlowDisabled => "auth_device_flow_disabled",
            Self::InvalidClientCredentials => "auth_invalid_client_credentials",
            Self::InvalidDeviceCode => "auth_invalid_device_code",
            Self::UnsupportedGrantType => "auth_unsupported_grant_type",
            Self::OAuthError => "auth_oauth_error",
            Self::EndpointNotFound => "auth_endpoint_not_found",
            Self::ReauthRequired => "auth_required",
            Self::NotAuthenticated => "auth_required",
            Self::Network => "auth_network",
            Self::Timeout => "auth_timeout",
            Self::Server => "auth_server_error",
            Self::UserVerificationFailed => "auth_user_verification_failed",
            Self::KeychainUnavailable => "keychain_unavailable",
            Self::SecretStoreFailure => "secret_store_error",
            Self::Internal => "auth_internal",
        }
    }

    /// Whether the failure is transient and a later user/sync retry may help.
    pub fn is_retryable(self) -> bool {
        matches!(self, Self::Network | Self::Timeout | Self::Server)
    }

    /// Whether the UI should present a re-authentication state.
    pub fn requires_reauth(self) -> bool {
        matches!(self, Self::ReauthRequired)
    }
}

/// Why re-authentication is required.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReauthReason {
    /// GitHub returned `bad_refresh_token`.
    BadRefreshToken,
    /// Stored refresh token is past `refresh_expires_at`.
    RefreshTokenExpired,
    /// Access token expired/needs refresh but no refresh token is stored.
    RefreshTokenMissing,
    /// Access token expired and cannot be refreshed.
    AccessTokenExpired,
    /// Refresh endpoint answered 400/401 or API rejected the token.
    Unauthorized,
    /// Access token was revoked (observed through a 401).
    Revoked,
}

/// Redacted auth service error.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// Operation was cancelled; polling stopped.
    Cancelled,
    /// Another Device Flow/poll operation is already in progress.
    InProgress,
    /// `poll()` was called without an active Device Flow.
    NoActiveFlow,
    /// Invalid public configuration (reason is static, non-secret).
    InvalidConfiguration(&'static str),
    /// Malformed or unexpected OAuth/API response (message is sanitized).
    InvalidResponse(String),
    /// Device/user code expired (`expired_token` or `expires_in` deadline).
    ExpiredToken,
    /// User denied authorization (`access_denied`).
    AccessDenied,
    /// Device Flow is not enabled for the GitHub App.
    DeviceFlowDisabled,
    /// Public Client ID/configuration rejected by GitHub.
    InvalidClientCredentials,
    /// Device code is invalid/expired (`incorrect_device_code` /
    /// `bad_verification_code`).
    InvalidDeviceCode,
    /// Grant type is not supported by the endpoint.
    UnsupportedGrantType,
    /// Other OAuth error; code/description are sanitized and non-secret.
    OAuthError {
        /// Sanitized OAuth error code.
        code: String,
        /// Optional redacted description.
        description: Option<String>,
    },
    /// OAuth endpoint returned 404 (wrong base URL/configuration).
    EndpointNotFound,
    /// Re-authentication is required; cache/settings must be preserved.
    ReauthRequired {
        /// Why re-authentication is required.
        reason: ReauthReason,
    },
    /// No connected account/credentials are available.
    NotAuthenticated,
    /// Transient network failure after bounded retries.
    Network {
        /// Sanitized transport message.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// Transient timeout after bounded retries.
    Timeout {
        /// Sanitized transport message.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// Server/rate-limit HTTP failure after bounded retries.
    Server {
        /// HTTP status code returned by the OAuth endpoint.
        status: u16,
        /// Sanitized message.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// Authorized-user verification through the API client failed.
    UserVerificationFailed {
        /// Classification from the API client.
        kind: ErrorKind,
        /// Sanitized message from the API client.
        message: String,
    },
    /// OS secret store operation failed (no plaintext fallback).
    SecretStore(SecretStoreError),
    /// Internal invariant or blocking task failure.
    Internal(&'static str),
}

impl AuthError {
    /// Stable coarse classification.
    pub fn kind(&self) -> AuthErrorKind {
        match self {
            Self::Cancelled => AuthErrorKind::Cancelled,
            Self::InProgress => AuthErrorKind::InProgress,
            Self::NoActiveFlow => AuthErrorKind::NoActiveFlow,
            Self::InvalidConfiguration(_) => AuthErrorKind::InvalidConfiguration,
            Self::InvalidResponse(_) => AuthErrorKind::InvalidResponse,
            Self::ExpiredToken => AuthErrorKind::ExpiredToken,
            Self::AccessDenied => AuthErrorKind::AccessDenied,
            Self::DeviceFlowDisabled => AuthErrorKind::DeviceFlowDisabled,
            Self::InvalidClientCredentials => AuthErrorKind::InvalidClientCredentials,
            Self::InvalidDeviceCode => AuthErrorKind::InvalidDeviceCode,
            Self::UnsupportedGrantType => AuthErrorKind::UnsupportedGrantType,
            Self::OAuthError { .. } => AuthErrorKind::OAuthError,
            Self::EndpointNotFound => AuthErrorKind::EndpointNotFound,
            Self::ReauthRequired { .. } => AuthErrorKind::ReauthRequired,
            Self::NotAuthenticated => AuthErrorKind::NotAuthenticated,
            Self::Network { .. } => AuthErrorKind::Network,
            Self::Timeout { .. } => AuthErrorKind::Timeout,
            Self::Server { .. } => AuthErrorKind::Server,
            Self::UserVerificationFailed { .. } => AuthErrorKind::UserVerificationFailed,
            Self::SecretStore(error) if error.is_keychain_unavailable() => {
                AuthErrorKind::KeychainUnavailable
            }
            Self::SecretStore(_) => AuthErrorKind::SecretStoreFailure,
            Self::Internal(_) => AuthErrorKind::Internal,
        }
    }

    /// Stable machine-readable code. Secret store errors preserve the stable
    /// `secret_store_*` codes from #12.
    pub fn code(&self) -> &'static str {
        match self {
            Self::SecretStore(error) => error.code(),
            _ => self.kind().code(),
        }
    }

    /// Whether this error means the OS secret store is unavailable. The IPC
    /// layer maps this to `keychain_unavailable` with no plaintext fallback.
    pub fn is_keychain_unavailable(&self) -> bool {
        matches!(self, Self::SecretStore(error) if error.is_keychain_unavailable())
    }

    /// Whether the UI should show a re-authentication state.
    pub fn requires_reauth(&self) -> bool {
        matches!(self, Self::ReauthRequired { .. })
    }

    /// Borrow the underlying secret-store error, when present.
    pub fn secret_store_error(&self) -> Option<&SecretStoreError> {
        match self {
            Self::SecretStore(error) => Some(error),
            _ => None,
        }
    }
}

impl fmt::Display for AuthError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("GitHub authorization was cancelled."),
            Self::InProgress => {
                formatter.write_str("Another GitHub authorization operation is in progress.")
            }
            Self::NoActiveFlow => {
                formatter.write_str("No active GitHub Device Flow is available to poll.")
            }
            Self::InvalidConfiguration(reason) => {
                write!(formatter, "Invalid GitHub auth configuration: {reason}.")
            }
            Self::InvalidResponse(message) => {
                write!(formatter, "Invalid GitHub auth response: {message}.")
            }
            Self::ExpiredToken => formatter
                .write_str("The GitHub device code expired. Start a new Device Flow to continue."),
            Self::AccessDenied => {
                formatter.write_str("GitHub authorization was denied by the user.")
            }
            Self::DeviceFlowDisabled => formatter.write_str(
                "Device Flow is disabled for this GitHub App. Enable it in the App settings.",
            ),
            Self::InvalidClientCredentials => {
                formatter.write_str("GitHub rejected the public Client ID configuration.")
            }
            Self::InvalidDeviceCode => {
                formatter.write_str("The GitHub device code is invalid or no longer valid.")
            }
            Self::UnsupportedGrantType => {
                formatter.write_str("GitHub does not support this authorization grant type.")
            }
            Self::OAuthError { code, description } => match description {
                Some(description) => {
                    write!(formatter, "GitHub OAuth error ({code}): {description}.")
                }
                None => write!(formatter, "GitHub OAuth error ({code})."),
            },
            Self::EndpointNotFound => {
                formatter.write_str("The GitHub OAuth endpoint was not found.")
            }
            Self::ReauthRequired { reason } => {
                write!(
                    formatter,
                    "GitHub re-authentication is required ({reason:?})."
                )
            }
            Self::NotAuthenticated => formatter.write_str("No GitHub account is connected."),
            Self::Network { message, attempts } => write!(
                formatter,
                "Network error after {attempts} attempt(s): {message}."
            ),
            Self::Timeout { message, attempts } => write!(
                formatter,
                "Request timed out after {attempts} attempt(s): {message}."
            ),
            Self::Server {
                status,
                message,
                attempts,
            } => write!(
                formatter,
                "GitHub OAuth server error ({status}) after {attempts} attempt(s): {message}."
            ),
            Self::UserVerificationFailed { kind, message } => write!(
                formatter,
                "Could not verify the authorized GitHub user ({kind:?}): {message}."
            ),
            Self::SecretStore(error) => write!(formatter, "{error}"),
            Self::Internal(reason) => write!(formatter, "Internal auth error: {reason}."),
        }
    }
}

impl std::error::Error for AuthError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::SecretStore(error) => Some(error),
            _ => None,
        }
    }
}

impl From<SecretStoreError> for AuthError {
    fn from(error: SecretStoreError) -> Self {
        Self::SecretStore(error)
    }
}

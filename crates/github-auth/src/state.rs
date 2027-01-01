//! Public, non-secret auth status types and internal runtime state helpers.

use serde::{Deserialize, Serialize};

use crate::error::AuthErrorKind;

/// Official GitHub verification URL shown to the user.
///
/// Arbitrary `verification_uri` values from the OAuth response are never
/// surfaced or opened (Device Flow phishing caveat).
pub const OFFICIAL_VERIFICATION_URI: &str = "https://github.com/login/device";

/// Public Device Flow prompt returned to the UI. It never contains
/// `device_code`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceFlowPrompt {
    /// Short code the user enters on GitHub (for example `WDJB-MJHT`).
    pub user_code: String,
    /// Always [`OFFICIAL_VERIFICATION_URI`].
    pub verification_uri: String,
    /// Code lifetime in seconds as reported by GitHub.
    pub expires_in: u64,
    /// Current polling interval in seconds (increases by 5s on `slow_down`).
    pub interval_secs: u64,
}

/// Non-secret account summary keyed by the stable numeric GitHub user id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthAccount {
    /// Stable numeric GitHub user id (also the keychain account key).
    pub account_id: u64,
    /// GitHub login when verified/cached; never a secret.
    pub login: Option<String>,
}

/// High-level auth lifecycle state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum AuthState {
    /// No connected account.
    Disconnected,
    /// Device Flow is pending; prompt (user code + official URL) is shown.
    Authorizing {
        /// Public Device Flow prompt.
        prompt: DeviceFlowPrompt,
    },
    /// Account is connected and credentials are in the OS secret store.
    Connected {
        /// Connected account summary.
        account: AuthAccount,
    },
    /// Credentials were revoked/expired; re-auth is required with cache kept.
    ReauthRequired {
        /// Previously connected account, when known.
        account: Option<AuthAccount>,
    },
}

/// Snapshot of auth status. Contains no tokens or device codes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthStatus {
    /// Current lifecycle state.
    pub state: AuthState,
    /// Last terminal/transient error classification, if any.
    pub last_error: Option<AuthErrorKind>,
}

impl AuthStatus {
    /// Convenience: connected account, if any.
    pub fn account(&self) -> Option<&AuthAccount> {
        match &self.state {
            AuthState::Connected { account } => Some(account),
            _ => None,
        }
    }

    /// Convenience: whether re-authentication is required.
    pub fn requires_reauth(&self) -> bool {
        matches!(self.state, AuthState::ReauthRequired { .. })
    }
}

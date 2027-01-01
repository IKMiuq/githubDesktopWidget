//! GitHub App Device Flow authentication for GitHub Desktop Widget (Vikunja #13).
//!
//! # Scope
//!
//! - GitHub App Device Flow (`POST /login/device/code` +
//!   `POST /login/oauth/access_token`): prompt (official verification URL +
//!   user code), one in-flight poll, `interval`, `slow_down` (+5s),
//!   `authorization_pending`, `expired_token`, `access_denied`,
//!   `device_flow_disabled`, terminal `incorrect_*` errors, bounded
//!   network/5xx retry within `expires_in`, cancellation and public errors.
//! - Authorized-user verification through the existing #14 `GitHubClient`
//!   (`GET /user`) before credentials are stored.
//! - Secure credential persistence exclusively through the existing #12
//!   `SecretStore`, keyed by the verified numeric GitHub user id.
//! - Refresh single-flight with rotation and atomic credential replacement
//!   without `client_secret`; `bad_refresh_token`/expiry/401 → re-auth with
//!   cache/settings preserved; explicit Disconnect deletes local keys.
//! - Restart-safe connected state is restored from the OS secret store by
//!   account id; ephemeral Device Flow state (`device_code`/`user_code`) is
//!   deliberately not persisted.
//! - No Tauri/Svelte, PAT, `client_secret`, app-side revoke endpoints or new
//!   API/store/DTO duplicates.
//!
//! # Security
//!
//! Tokens and device codes never appear in `Debug`/`Display`, status DTOs,
//! errors, request debug output or logs; token/device-code buffers use
//! `zeroize`. `AuthStatus`/`DeviceFlowPrompt` are safe to pass through IPC.

#![forbid(unsafe_code)]

mod error;
mod http;
mod oauth;
mod service;
mod state;

pub use error::{AuthError, AuthErrorKind, ReauthReason};
pub use github_api_client::{
    ClientConfig, ErrorKind, JitterSource, TimeSource, Transport, TransportError,
};
pub use http::GitHubOAuthTransport;
pub use oauth::{OAuthFuture, OAuthResponse, OAuthTransport};
pub use service::{AuthConfig, AuthDependencies, AuthService, AuthTokenProvider};
pub use state::{AuthAccount, AuthState, AuthStatus, DeviceFlowPrompt, OFFICIAL_VERIFICATION_URI};

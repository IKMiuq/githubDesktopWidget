use std::time::{Duration, SystemTime};

use github_api_client::{ErrorKind, GitHubError};
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

const MAX_ERROR_MESSAGE_CHARS: usize = 512;

/// Coarse error classification exposed in sync status.
///
/// Values mirror the `ErrorKind` snake_case names from the #6A API contract,
/// plus local `cache`/`internal` failures. Tokens and raw bodies never appear
/// in messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncErrorKind {
    /// No connection, DNS/TLS failure, connection reset.
    Network,
    /// Request or transport timeout.
    Timeout,
    /// 401: token missing/invalid/expired/revoked.
    Authentication,
    /// 403 permission failure.
    PermissionDenied,
    /// 404 missing/not accessible.
    NotFound,
    /// 410 removed resource/API version.
    Gone,
    /// 400/422 validation failure.
    Validation,
    /// 403/429/GraphQL rate limit.
    RateLimited,
    /// 5xx after bounded retries.
    Server,
    /// GraphQL 200 with errors/partial data.
    GraphQl,
    /// Request cancelled by shutdown/caller.
    Cancelled,
    /// Invalid local request.
    InvalidRequest,
    /// Malformed response.
    InvalidResponse,
    /// Other unexpected HTTP status.
    UnexpectedStatus,
    /// Local cache transaction failure.
    Cache,
    /// Invalid executor result or internal invariant.
    Internal,
}

impl From<ErrorKind> for SyncErrorKind {
    fn from(kind: ErrorKind) -> Self {
        match kind {
            ErrorKind::Network => Self::Network,
            ErrorKind::Timeout => Self::Timeout,
            ErrorKind::Authentication => Self::Authentication,
            ErrorKind::PermissionDenied => Self::PermissionDenied,
            ErrorKind::NotFound => Self::NotFound,
            ErrorKind::Gone => Self::Gone,
            ErrorKind::Validation => Self::Validation,
            ErrorKind::RateLimited => Self::RateLimited,
            ErrorKind::Server => Self::Server,
            ErrorKind::GraphQl => Self::GraphQl,
            ErrorKind::Cancelled => Self::Cancelled,
            ErrorKind::InvalidRequest => Self::InvalidRequest,
            ErrorKind::InvalidResponse => Self::InvalidResponse,
            ErrorKind::UnexpectedStatus => Self::UnexpectedStatus,
        }
    }
}

/// Last sync error safe to expose in status/IPC.
///
/// Mirrors the normalized backend error shape from
/// `docs/api/API-CONTRACTS.md` §5.2 (`kind`, `message`, `retryable`,
/// `retry_after_ms`, `retry_at`, optional endpoint/resource/permissions) plus
/// an `occurred_at` timestamp for the status event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncErrorInfo {
    /// Closed error classification.
    pub kind: SyncErrorKind,
    /// Redacted, truncated diagnostic message.
    pub message: String,
    /// Whether a later attempt may succeed automatically.
    pub retryable: bool,
    /// `Retry-After` duration in milliseconds, when known.
    pub retry_after_ms: Option<u64>,
    /// Wall-clock instant when the next attempt may succeed.
    pub retry_at: Option<SystemTime>,
    /// Rate-limit resource (`core`, `graphql`, ...), when known.
    pub resource: Option<String>,
    /// `X-Accepted-GitHub-Permissions`, when known.
    pub accepted_permissions: Option<String>,
    /// Redacted endpoint label (`GET https://api.github.com/...`), when known.
    pub endpoint: Option<String>,
    /// When the error was observed.
    pub occurred_at: SystemTime,
}

impl SyncErrorInfo {
    /// Map a typed #14 client error into a safe status error.
    pub fn from_github(error: &GitHubError, occurred_at: SystemTime) -> Self {
        let (endpoint, resource, accepted_permissions) = match error {
            GitHubError::Authentication { endpoint, .. }
            | GitHubError::NotFound { endpoint, .. }
            | GitHubError::Gone { endpoint, .. }
            | GitHubError::Server { endpoint, .. }
            | GitHubError::UnexpectedStatus { endpoint, .. }
            | GitHubError::InvalidResponse { endpoint, .. } => (Some(endpoint.clone()), None, None),
            GitHubError::PermissionDenied {
                endpoint,
                accepted_permissions,
                ..
            } => (Some(endpoint.clone()), None, accepted_permissions.clone()),
            GitHubError::Validation { endpoint, .. } => (Some(endpoint.clone()), None, None),
            GitHubError::RateLimited { resource, .. } => (None, resource.clone(), None),
            GitHubError::GraphQl { .. }
            | GitHubError::Network { .. }
            | GitHubError::Timeout { .. }
            | GitHubError::Cancelled
            | GitHubError::InvalidRequest { .. } => (None, None, None),
        };
        let retry_after_ms = match error {
            GitHubError::RateLimited { retry_after, .. } => {
                retry_after.and_then(duration_to_millis)
            }
            _ => None,
        };
        Self {
            kind: SyncErrorKind::from(error.kind()),
            message: truncate_message(&error.to_string()),
            retryable: error.is_retryable(),
            retry_after_ms,
            retry_at: error.retry_at(),
            resource,
            accepted_permissions,
            endpoint,
            occurred_at,
        }
    }

    /// Status error for a failed local cache transaction.
    pub fn cache(message: impl Into<String>, occurred_at: SystemTime) -> Self {
        Self {
            kind: SyncErrorKind::Cache,
            message: truncate_message(&message.into()),
            retryable: false,
            retry_after_ms: None,
            retry_at: None,
            resource: None,
            accepted_permissions: None,
            endpoint: None,
            occurred_at,
        }
    }

    /// Status error for an internal scheduler/executor invariant failure.
    pub fn internal(message: impl Into<String>, occurred_at: SystemTime) -> Self {
        Self {
            kind: SyncErrorKind::Internal,
            message: truncate_message(&message.into()),
            retryable: false,
            retry_after_ms: None,
            retry_at: None,
            resource: None,
            accepted_permissions: None,
            endpoint: None,
            occurred_at,
        }
    }

    /// Status error describing an active rate-limit pause.
    pub fn rate_limited_until(until: SystemTime, now: SystemTime) -> Self {
        let wait = until.duration_since(now).unwrap_or(Duration::ZERO);
        Self {
            kind: SyncErrorKind::RateLimited,
            message: format!(
                "rate limit active; next attempt after {}",
                format_timestamp(until)
            ),
            retryable: true,
            retry_after_ms: duration_to_millis(wait),
            retry_at: Some(until),
            resource: None,
            accepted_permissions: None,
            endpoint: None,
            occurred_at: now,
        }
    }
}

/// Redact nothing further (client errors are already redacted) but bound
/// message size before exposing it through status/IPC.
pub(crate) fn truncate_message(input: &str) -> String {
    if input.chars().count() <= MAX_ERROR_MESSAGE_CHARS {
        return input.to_string();
    }
    let mut output: String = input.chars().take(MAX_ERROR_MESSAGE_CHARS).collect();
    output.push('…');
    output
}

pub(crate) fn duration_to_millis(duration: Duration) -> Option<u64> {
    u64::try_from(duration.as_millis()).ok()
}

/// Format a wall-clock instant as RFC 3339 UTC for status DTOs and errors.
pub(crate) fn format_timestamp(time: SystemTime) -> String {
    OffsetDateTime::from(time)
        .format(&Rfc3339)
        .unwrap_or_else(|_| "1970-01-01T00:00:00Z".to_string())
}

/// Format an optional timestamp for status DTOs.
pub(crate) fn format_timestamp_opt(time: Option<SystemTime>) -> Option<String> {
    time.map(format_timestamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_rate_limit_and_permission_errors_without_secrets() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let rate_limited = GitHubError::RateLimited {
            resource: Some("core".to_string()),
            retry_after: Some(Duration::from_secs(120)),
            retry_at: Some(now + Duration::from_secs(120)),
            message: "secondary rate limit exceeded".to_string(),
            attempts: 1,
        };
        let info = SyncErrorInfo::from_github(&rate_limited, now);
        assert_eq!(info.kind, SyncErrorKind::RateLimited);
        assert!(info.retryable);
        assert_eq!(info.retry_after_ms, Some(120_000));
        assert_eq!(info.retry_at, Some(now + Duration::from_secs(120)));
        assert_eq!(info.resource.as_deref(), Some("core"));
        assert!(!info.message.contains("gh"));

        let permission = GitHubError::PermissionDenied {
            endpoint: "GET https://api.github.com/issues".to_string(),
            message: "Resource not accessible by integration".to_string(),
            accepted_permissions: Some("issues".to_string()),
        };
        let info = SyncErrorInfo::from_github(&permission, now);
        assert_eq!(info.kind, SyncErrorKind::PermissionDenied);
        assert!(!info.retryable);
        assert_eq!(info.accepted_permissions.as_deref(), Some("issues"));
        assert_eq!(
            info.endpoint.as_deref(),
            Some("GET https://api.github.com/issues")
        );
    }

    #[test]
    fn truncates_long_messages_and_formats_timestamps() {
        let long = format!("x{}", "y".repeat(800));
        let truncated = truncate_message(&long);
        assert!(truncated.chars().count() <= MAX_ERROR_MESSAGE_CHARS + 1);
        assert!(truncated.ends_with('…'));

        let epoch = SystemTime::UNIX_EPOCH;
        assert_eq!(format_timestamp(epoch), "1970-01-01T00:00:00Z");
        assert_eq!(format_timestamp_opt(None), None);
    }
}

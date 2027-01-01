//! Typed, redacted error model for the GitHub API client.

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

/// Coarse error classification for UI/fallback mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    /// No connection, DNS/TLS failure, connection reset.
    Network,
    /// Request or transport timeout.
    Timeout,
    /// 401: token missing/invalid/expired/revoked; no retry loop.
    Authentication,
    /// 403 permission / resource not accessible by the integration.
    PermissionDenied,
    /// 404: missing, private, or not installed.
    NotFound,
    /// 410: removed resource or unsupported API version.
    Gone,
    /// 400/422: validation error, e.g. search without required qualifier.
    Validation,
    /// 403/429 rate limit, primary or secondary.
    RateLimited,
    /// 5xx after bounded retries.
    Server,
    /// GraphQL 200 with `errors` or partial data.
    GraphQl,
    /// Request cancelled by caller or shutdown.
    Cancelled,
    /// Client-side invalid request (bad path, mutation blocked, etc.).
    InvalidRequest,
    /// Malformed/unexpected response (invalid JSON, bad Link host).
    InvalidResponse,
    /// Other unexpected HTTP status.
    UnexpectedStatus,
}

/// One GraphQL error entry from a 200 response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GraphQlError {
    /// Human-readable error message (already redacted by the client).
    pub message: String,
    /// GraphQL error `type` (for example `RATE_LIMITED`).
    #[serde(rename = "type", default)]
    pub error_type: Option<String>,
    /// Field path, when provided.
    #[serde(default)]
    pub path: Option<Vec<serde_json::Value>>,
    /// Optional extensions object.
    #[serde(default)]
    pub extensions: Option<serde_json::Value>,
}

impl GraphQlError {
    /// Create a sanitized GraphQL error entry.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            error_type: None,
            path: None,
            extensions: None,
        }
    }

    /// True when this error represents a GraphQL rate limit.
    pub fn is_rate_limited(&self) -> bool {
        let error_type = self
            .error_type
            .as_deref()
            .unwrap_or_default()
            .to_ascii_uppercase();
        let message = self.message.to_ascii_lowercase();
        error_type == "RATE_LIMITED"
            || message.contains("rate limit")
            || message.contains("secondary rate")
            || message.contains("abuse detection")
    }
}

/// Typed client error. Messages are sanitized and truncated; tokens, auth
/// headers and raw request bodies are never stored.
#[derive(Debug, Clone, thiserror::Error)]
pub enum GitHubError {
    /// Network failure after bounded retries.
    #[error("network error after {attempts} attempt(s): {message}")]
    Network {
        /// Redacted transport description.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// Timeout after bounded retries.
    #[error("request timed out after {attempts} attempt(s): {message}")]
    Timeout {
        /// Redacted transport description.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// 401 from REST, or GraphQL auth-related 401.
    #[error("authentication required for {endpoint}: {message}")]
    Authentication {
        /// Method and path only (no query string).
        endpoint: String,
        /// Redacted server message.
        message: String,
    },
    /// 403 permission failure (not a rate limit).
    #[error("permission denied for {endpoint}: {message}")]
    PermissionDenied {
        /// Method and path only.
        endpoint: String,
        /// Redacted server message.
        message: String,
        /// `X-Accepted-GitHub-Permissions` value when present.
        accepted_permissions: Option<String>,
    },
    /// 404 (private/missing/not installed). Callers should hide or negative-cache.
    #[error("not found for {endpoint}: {message}")]
    NotFound {
        /// Method and path only.
        endpoint: String,
        /// Redacted server message.
        message: String,
    },
    /// 410 Gone: removed resource or unsupported API version.
    #[error("gone for {endpoint}: {message}")]
    Gone {
        /// Method and path only.
        endpoint: String,
        /// Redacted server message.
        message: String,
    },
    /// 400/422 validation failure. Never retried.
    #[error("validation error ({status}) for {endpoint}: {message}")]
    Validation {
        /// Method and path only.
        endpoint: String,
        /// HTTP status code.
        status: u16,
        /// Redacted server message.
        message: String,
    },
    /// Rate limit (primary or secondary), with computed retry information.
    #[error("rate limited{}: {message}",
        retry_after.map(|d| format!(" (retry after {}s)", d.as_secs())).unwrap_or_default())]
    RateLimited {
        /// Rate limit resource (`core`, `search`, `graphql`, ...), when known.
        resource: Option<String>,
        /// Duration requested by `Retry-After`, when present.
        retry_after: Option<Duration>,
        /// Wall-clock instant at which requests may resume, when known.
        retry_at: Option<SystemTime>,
        /// Redacted server message.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// 5xx after bounded retries.
    #[error("server error ({status}) for {endpoint} after {attempts} attempt(s): {message}")]
    Server {
        /// Method and path only.
        endpoint: String,
        /// HTTP status code.
        status: u16,
        /// Redacted server message.
        message: String,
        /// Number of attempts performed.
        attempts: u32,
    },
    /// GraphQL 200 with `errors` and no usable data, or non-rate-limit GraphQL error.
    #[error("GraphQL error (partial={partial}): {message}")]
    GraphQl {
        /// Whether `data` was also present in the response.
        partial: bool,
        /// Individual GraphQL errors.
        errors: Vec<GraphQlError>,
        /// Concatenated redacted messages.
        message: String,
    },
    /// Request cancelled before completion.
    #[error("request cancelled")]
    Cancelled,
    /// Client-side invalid request.
    #[error("invalid request: {message}")]
    InvalidRequest {
        /// Explanation.
        message: String,
    },
    /// Malformed response or invalid link/JSON.
    #[error("invalid response from {endpoint}: {message}")]
    InvalidResponse {
        /// Method and path only.
        endpoint: String,
        /// Explanation.
        message: String,
    },
    /// Unexpected non-success HTTP status.
    #[error("unexpected status {status} for {endpoint}: {message}")]
    UnexpectedStatus {
        /// Method and path only.
        endpoint: String,
        /// HTTP status code.
        status: u16,
        /// Redacted server message.
        message: String,
    },
}

impl GitHubError {
    /// Coarse classification for UI fallback/retry decisions.
    pub fn kind(&self) -> ErrorKind {
        match self {
            Self::Network { .. } => ErrorKind::Network,
            Self::Timeout { .. } => ErrorKind::Timeout,
            Self::Authentication { .. } => ErrorKind::Authentication,
            Self::PermissionDenied { .. } => ErrorKind::PermissionDenied,
            Self::NotFound { .. } => ErrorKind::NotFound,
            Self::Gone { .. } => ErrorKind::Gone,
            Self::Validation { .. } => ErrorKind::Validation,
            Self::RateLimited { .. } => ErrorKind::RateLimited,
            Self::Server { .. } => ErrorKind::Server,
            Self::GraphQl { .. } => ErrorKind::GraphQl,
            Self::Cancelled => ErrorKind::Cancelled,
            Self::InvalidRequest { .. } => ErrorKind::InvalidRequest,
            Self::InvalidResponse { .. } => ErrorKind::InvalidResponse,
            Self::UnexpectedStatus { .. } => ErrorKind::UnexpectedStatus,
        }
    }

    /// True when the caller may retry later (with backoff / retry_at).
    pub fn is_retryable(&self) -> bool {
        matches!(
            self.kind(),
            ErrorKind::Network | ErrorKind::Timeout | ErrorKind::RateLimited | ErrorKind::Server
        )
    }

    /// When rate limited, the instant at which the next request may succeed.
    pub fn retry_at(&self) -> Option<SystemTime> {
        match self {
            Self::RateLimited { retry_at, .. } => *retry_at,
            _ => None,
        }
    }
}

/// Result alias used throughout the crate.
pub type Result<T> = std::result::Result<T, GitHubError>;

/// Redact secrets from arbitrary diagnostic text.
///
/// Replaces:
/// - the exact known token, when provided;
/// - `Bearer <value>` / `token <value>` patterns;
/// - common GitHub token prefixes (`ghu_`, `ghr_`, `ghs_`, `gho_`, `ghp_`,
///   `github_pat_`) and the following token characters.
pub fn redact_text(input: &str, known_secret: Option<&str>) -> String {
    let mut output = input.to_string();
    if let Some(secret) = known_secret {
        if !secret.is_empty() {
            output = output.replace(secret, "[REDACTED]");
        }
    }
    output = redact_prefixed_tokens(&output);
    output = redact_auth_scheme_values(&output);
    truncate_chars(&output, 512)
}

fn redact_prefixed_tokens(input: &str) -> String {
    const PREFIXES: &[&str] = &["github_pat_", "ghu_", "ghr_", "ghs_", "gho_", "ghp_"];
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len());
    let mut index = 0;
    while index < bytes.len() {
        let rest = &input[index..];
        let mut matched = None;
        for prefix in PREFIXES {
            if rest.len() >= prefix.len()
                && rest.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
            {
                matched = Some(prefix.len());
                break;
            }
        }
        if let Some(prefix_len) = matched {
            let mut end = index + prefix_len;
            while end < bytes.len()
                && (bytes[end].is_ascii_alphanumeric() || bytes[end] == b'_' || bytes[end] == b'-')
            {
                end += 1;
            }
            if end > index + prefix_len {
                output.push_str("[REDACTED]");
                index = end;
                continue;
            }
            output.push_str(&input[index..index + prefix_len]);
            index += prefix_len;
            continue;
        }
        let ch = rest.chars().next().expect("non-empty rest");
        output.push(ch);
        index += ch.len_utf8();
    }
    output
}

fn redact_auth_scheme_values(input: &str) -> String {
    let mut remaining = input.to_string();
    for scheme in ["bearer ", "token "] {
        let mut cursor = 0usize;
        loop {
            if cursor >= remaining.len() {
                break;
            }
            let haystack = remaining.to_ascii_lowercase();
            let Some(offset) = haystack[cursor..].find(scheme) else {
                break;
            };
            let start = cursor + offset;
            let value_start = start + scheme.len();
            if value_start >= remaining.len() {
                break;
            }
            let bytes = remaining.as_bytes();
            let mut end = value_start;
            while end < bytes.len() && !bytes[end].is_ascii_whitespace() {
                end += 1;
            }
            if end == value_start {
                cursor = value_start;
                continue;
            }
            remaining.replace_range(value_start..end, "[REDACTED]");
            cursor = value_start + "[REDACTED]".len();
        }
    }
    remaining
}

fn truncate_chars(input: &str, max_chars: usize) -> String {
    if input.chars().count() <= max_chars {
        return input.to_string();
    }
    let mut out: String = input.chars().take(max_chars).collect();
    out.push('…');
    out
}

/// Extract the human-readable `message` from a GitHub REST error body.
pub(crate) fn extract_rest_message(body: &[u8]) -> Option<String> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    if let Some(message) = value.get("message").and_then(|v| v.as_str()) {
        return Some(message.to_string());
    }
    if let Some(error) = value.get("error") {
        if let Some(text) = error.as_str() {
            return Some(text.to_string());
        }
        if let Some(text) = error.get("message").and_then(|v| v.as_str()) {
            return Some(text.to_string());
        }
    }
    None
}

/// Extract a flat list of GraphQL error messages from a raw body.
pub(crate) fn extract_graphql_errors(body: &[u8]) -> Vec<GraphQlError> {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(body) else {
        return Vec::new();
    };
    let Some(errors) = value.get("errors").and_then(|v| v.as_array()) else {
        return Vec::new();
    };
    errors
        .iter()
        .map(|entry| {
            if let Some(message) = entry.as_str() {
                GraphQlError::new(message)
            } else if let Some(message) = entry.get("message").and_then(|v| v.as_str()) {
                let mut parsed = GraphQlError::new(message);
                parsed.error_type = entry
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(ToString::to_string);
                parsed.extensions = entry.get("extensions").cloned();
                parsed
            } else {
                GraphQlError::new(entry.to_string())
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redacts_known_token_and_patterns() {
        let text = "failed with token test-access-token and ghu_abcdef123 and Bearer xyz987";
        let redacted = redact_text(text, Some("test-access-token"));
        assert!(!redacted.contains("test-access-token"));
        assert!(!redacted.contains("ghu_abcdef123"));
        assert!(!redacted.contains("xyz987"));
        assert!(redacted.contains("[REDACTED]"));
    }

    #[test]
    fn handles_edge_case_redaction_inputs() {
        let redacted = redact_text("bearer  and token   tail", None);
        assert_eq!(redacted, "bearer  and token   tail");
        assert_eq!(redact_text("Bearer    ", None), "Bearer    ");
        let unicode = redact_text("привет ghu_abc123 мир", None);
        assert!(!unicode.contains("ghu_abc123"));
        assert!(unicode.contains("привет"));
    }

    #[test]
    fn truncates_long_messages() {
        let long = "x".repeat(600);
        let redacted = redact_text(&long, None);
        assert!(redacted.chars().count() <= 513);
    }

    #[test]
    fn extracts_rest_and_graphql_messages() {
        assert_eq!(
            extract_rest_message(br#"{"message":"Requires authentication"}"#).as_deref(),
            Some("Requires authentication")
        );
        let errors = extract_graphql_errors(
            br#"{"errors":[{"message":"API rate limit exceeded","type":"RATE_LIMITED"}]}"#,
        );
        assert_eq!(errors.len(), 1);
        assert!(errors[0].is_rate_limited());
    }
}

//! GitHub App Device Flow / refresh OAuth protocol types and response parsing.
//!
//! This module never exposes token storage or API calls; it defines the
//! `OAuthTransport` boundary (implemented over the existing HTTP transport
//! from #14) and tolerant JSON parsing for the documented OAuth responses.

use std::fmt;
use std::future::Future;
use std::pin::Pin;

use github_api_client::error::redact_text;
use github_api_client::TransportError;
use serde::Deserialize;
use zeroize::{Zeroize, Zeroizing};

use crate::error::{AuthError, ReauthReason};

/// Public Client ID parameter/scope constants.
pub(crate) const DEVICE_CODE_GRANT_TYPE: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// OAuth grant type used by the refresh endpoint.
pub(crate) const REFRESH_GRANT_TYPE: &str = "refresh_token";
/// Optional scope that requests an expiring token when App expiry is off.
pub(crate) const OFFLINE_ACCESS_SCOPE: &str = "offline_access";
/// Default device code lifetime in seconds.
pub(crate) const DEFAULT_EXPIRES_IN_SECS: u64 = 900;
/// Default polling interval in seconds.
pub(crate) const DEFAULT_INTERVAL_SECS: u64 = 5;
/// Interval increment required on `slow_down`.
pub(crate) const SLOW_DOWN_INCREMENT_SECS: u64 = 5;

/// Raw OAuth HTTP response with a zeroized body. `Debug` hides the body.
pub struct OAuthResponse {
    status: u16,
    body: Zeroizing<Vec<u8>>,
}

impl OAuthResponse {
    /// Build a response from a status code and raw body bytes.
    pub fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: Zeroizing::new(body.into()),
        }
    }

    /// HTTP status code.
    pub fn status(&self) -> u16 {
        self.status
    }

    pub(crate) fn body(&self) -> &[u8] {
        &self.body
    }
}

impl fmt::Debug for OAuthResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("OAuthResponse")
            .field("status", &self.status)
            .field("body_len", &self.body.len())
            .finish()
    }
}

/// Boxed future returned by [`OAuthTransport`].
pub type OAuthFuture<'a> =
    Pin<Box<dyn Future<Output = Result<OAuthResponse, TransportError>> + Send + 'a>>;

/// Transport boundary for the three GitHub OAuth Device Flow operations.
///
/// Production code uses [`crate::GitHubOAuthTransport`] over #14's
/// `Transport`; tests can substitute any implementation.
pub trait OAuthTransport: Send + Sync {
    /// `POST /login/device/code` with public `client_id`.
    fn request_device_code<'a>(
        &'a self,
        client_id: &'a str,
        offline_access: bool,
    ) -> OAuthFuture<'a>;

    /// `POST /login/oauth/access_token` with `device_code` grant.
    fn poll_access_token<'a>(&'a self, client_id: &'a str, device_code: &'a str)
        -> OAuthFuture<'a>;

    /// `POST /login/oauth/access_token` with `refresh_token` grant.
    ///
    /// No `client_secret` is ever sent for Device Flow tokens.
    fn refresh_access_token<'a>(
        &'a self,
        client_id: &'a str,
        refresh_token: &'a str,
    ) -> OAuthFuture<'a>;
}

/// Parsed `POST /login/device/code` success payload. `device_code` is kept in
/// `Zeroizing` memory and never surfaced in status/errors.
pub(crate) struct DeviceCodeGrant {
    pub(crate) device_code: Zeroizing<String>,
    pub(crate) user_code: String,
    pub(crate) expires_in: u64,
    pub(crate) interval: u64,
}

/// Parsed OAuth token success payload; token fields are zeroized on drop.
pub(crate) struct TokenGrant {
    pub(crate) access_token: Zeroizing<String>,
    pub(crate) refresh_token: Option<Zeroizing<String>>,
    pub(crate) expires_in: Option<u64>,
    pub(crate) refresh_token_expires_in: Option<u64>,
}

/// Sanitized OAuth error payload from GitHub.
pub(crate) struct OAuthErrorPayload {
    pub(crate) code: String,
    pub(crate) description: Option<String>,
    pub(crate) interval: Option<u64>,
}

/// Parsed token-endpoint outcome.
pub(crate) enum TokenResponseOutcome {
    Success(TokenGrant),
    OAuthError(OAuthErrorPayload),
    HttpRejected { status: u16 },
    EndpointNotFound,
}

#[derive(Deserialize)]
struct RawDeviceCodeResponse {
    #[serde(default)]
    device_code: Option<String>,
    #[serde(default)]
    user_code: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    verification_uri: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    interval: Option<u64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
}

impl Drop for RawDeviceCodeResponse {
    fn drop(&mut self) {
        if let Some(device_code) = self.device_code.as_mut() {
            device_code.zeroize();
        }
    }
}

#[derive(Deserialize)]
struct RawTokenResponse {
    #[serde(default)]
    access_token: Option<String>,
    #[serde(default)]
    token_type: Option<String>,
    #[serde(default)]
    #[allow(dead_code)]
    scope: Option<String>,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    refresh_token_expires_in: Option<u64>,
    #[serde(default)]
    error: Option<String>,
    #[serde(default)]
    error_description: Option<String>,
    #[serde(default)]
    interval: Option<u64>,
}

impl Drop for RawTokenResponse {
    fn drop(&mut self) {
        if let Some(access_token) = self.access_token.as_mut() {
            access_token.zeroize();
        }
        if let Some(refresh_token) = self.refresh_token.as_mut() {
            refresh_token.zeroize();
        }
    }
}

/// Parse `POST /login/device/code`.
pub(crate) fn parse_device_code_response(
    response: OAuthResponse,
) -> Result<DeviceCodeGrant, AuthError> {
    match response.status() {
        200..=299 => {
            let mut raw: RawDeviceCodeResponse =
                serde_json::from_slice(response.body()).map_err(|_| {
                    AuthError::InvalidResponse(
                        "device code endpoint returned invalid JSON".to_string(),
                    )
                })?;
            if let Some(error) = raw.error.take().filter(|value| !value.trim().is_empty()) {
                let payload = OAuthErrorPayload {
                    code: sanitize_error_code(&error),
                    description: sanitize_optional_text(raw.error_description.take(), None),
                    interval: raw.interval,
                };
                return Err(payload_to_terminal_error(payload));
            }
            let device_code = raw
                .device_code
                .take()
                .filter(|value| is_valid_secret_token(value))
                .ok_or_else(|| {
                    AuthError::InvalidResponse(
                        "device code response did not include a valid device_code".to_string(),
                    )
                })?;
            let user_code = raw
                .user_code
                .take()
                .filter(|value| is_valid_user_code(value))
                .ok_or_else(|| {
                    AuthError::InvalidResponse(
                        "device code response did not include a valid user_code".to_string(),
                    )
                })?;
            Ok(DeviceCodeGrant {
                device_code: Zeroizing::new(device_code),
                user_code,
                expires_in: raw.expires_in.unwrap_or(DEFAULT_EXPIRES_IN_SECS),
                interval: raw.interval.unwrap_or(DEFAULT_INTERVAL_SECS).max(1),
            })
        }
        404 => Err(AuthError::EndpointNotFound),
        500..=599 | 429 => Err(AuthError::Server {
            status: response.status(),
            message: format!("device code endpoint returned HTTP {}", response.status()),
            attempts: 1,
        }),
        status => {
            if let Ok(mut raw) = serde_json::from_slice::<RawDeviceCodeResponse>(response.body()) {
                if let Some(error) = raw.error.take().filter(|value| !value.trim().is_empty()) {
                    let payload = OAuthErrorPayload {
                        code: sanitize_error_code(&error),
                        description: sanitize_optional_text(raw.error_description.take(), None),
                        interval: raw.interval,
                    };
                    return Err(payload_to_terminal_error(payload));
                }
            }
            Err(AuthError::InvalidResponse(format!(
                "device code endpoint returned HTTP {status}"
            )))
        }
    }
}

/// Parse `POST /login/oauth/access_token` for device-poll and refresh calls.
pub(crate) fn parse_token_response(
    response: OAuthResponse,
    known_secret: Option<&str>,
) -> Result<TokenResponseOutcome, AuthError> {
    let status = response.status();
    if status == 404 {
        return Ok(TokenResponseOutcome::EndpointNotFound);
    }

    let parsed = serde_json::from_slice::<RawTokenResponse>(response.body());
    let mut raw = match parsed {
        Ok(raw) => raw,
        Err(_) if (200..=299).contains(&status) => {
            return Err(AuthError::InvalidResponse(
                "token endpoint returned invalid JSON".to_string(),
            ));
        }
        Err(_) => return Ok(TokenResponseOutcome::HttpRejected { status }),
    };

    if let Some(error) = raw.error.take().filter(|value| !value.trim().is_empty()) {
        return Ok(TokenResponseOutcome::OAuthError(OAuthErrorPayload {
            code: sanitize_error_code(&error),
            description: sanitize_optional_text(raw.error_description.take(), known_secret),
            interval: raw.interval,
        }));
    }

    if !(200..=299).contains(&status) {
        return Ok(TokenResponseOutcome::HttpRejected { status });
    }

    if let Some(token_type) = raw.token_type.as_deref() {
        if !token_type.trim().is_empty() && !token_type.eq_ignore_ascii_case("bearer") {
            return Err(AuthError::InvalidResponse(
                "token endpoint returned an unsupported token_type".to_string(),
            ));
        }
    }

    let access_token = raw
        .access_token
        .take()
        .filter(|value| is_valid_secret_token(value))
        .ok_or_else(|| {
            AuthError::InvalidResponse(
                "token response did not include a valid access_token".to_string(),
            )
        })?;
    let refresh_token = match raw.refresh_token.take() {
        Some(value) if value.is_empty() => None,
        Some(value) if is_valid_secret_token(&value) => Some(Zeroizing::new(value)),
        Some(_) => {
            return Err(AuthError::InvalidResponse(
                "token response contained an invalid refresh_token".to_string(),
            ));
        }
        None => None,
    };

    Ok(TokenResponseOutcome::Success(TokenGrant {
        access_token: Zeroizing::new(access_token),
        refresh_token,
        expires_in: raw.expires_in,
        refresh_token_expires_in: raw.refresh_token_expires_in,
    }))
}

/// Map a non-transient OAuth error payload to a typed auth error.
pub(crate) fn payload_to_terminal_error(payload: OAuthErrorPayload) -> AuthError {
    match payload.code.as_str() {
        "expired_token" => AuthError::ExpiredToken,
        "access_denied" => AuthError::AccessDenied,
        "device_flow_disabled" => AuthError::DeviceFlowDisabled,
        "incorrect_client_credentials" => AuthError::InvalidClientCredentials,
        "incorrect_device_code" | "bad_verification_code" => AuthError::InvalidDeviceCode,
        "unsupported_grant_type" => AuthError::UnsupportedGrantType,
        "bad_refresh_token" => AuthError::ReauthRequired {
            reason: ReauthReason::BadRefreshToken,
        },
        _ => AuthError::OAuthError {
            code: payload.code,
            description: payload.description,
        },
    }
}

fn is_valid_secret_token(value: &str) -> bool {
    !value.is_empty() && !value.chars().any(char::is_control)
}

fn is_valid_user_code(value: &str) -> bool {
    let trimmed = value.trim();
    !trimmed.is_empty() && !trimmed.chars().any(char::is_control)
}

fn sanitize_error_code(raw: &str) -> String {
    let trimmed = raw.trim();
    if !trimmed.is_empty()
        && trimmed.len() <= 64
        && trimmed
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '-')
    {
        trimmed.to_ascii_lowercase()
    } else {
        "invalid_error_code".to_string()
    }
}

/// Redact secrets and control characters, truncate for safe diagnostics.
pub(crate) fn sanitize_text(input: &str, known_secret: Option<&str>) -> String {
    let redacted = redact_text(input, known_secret);
    let cleaned: String = redacted
        .chars()
        .map(|ch| if ch.is_control() { ' ' } else { ch })
        .collect();
    let trimmed = cleaned.trim();
    let mut chars = trimmed.chars();
    let mut output: String = chars.by_ref().take(256).collect();
    if chars.next().is_some() {
        output.push('…');
    }
    output
}

fn sanitize_optional_text(input: Option<String>, known_secret: Option<&str>) -> Option<String> {
    input
        .map(|value| sanitize_text(&value, known_secret))
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_device_code_response_with_defaults_and_ignores_uri() {
        let response = OAuthResponse::new(
            200,
            br#"{"device_code":"device-code-synthetic-01","user_code":"WDJB-MJHT","verification_uri":"https://evil.example/device","expires_in":900,"interval":5}"#.to_vec(),
        );
        let grant = parse_device_code_response(response).expect("valid device code response");
        assert_eq!(grant.user_code, "WDJB-MJHT");
        assert_eq!(grant.expires_in, 900);
        assert_eq!(grant.interval, 5);
        assert_eq!(&*grant.device_code, "device-code-synthetic-01");
    }

    #[test]
    fn device_code_response_uses_documented_defaults_and_validates_fields() {
        let response = OAuthResponse::new(
            200,
            br#"{"device_code":"device-code-synthetic-02","user_code":"ABCD-EFGH"}"#.to_vec(),
        );
        let grant = parse_device_code_response(response).expect("defaults apply");
        assert_eq!(grant.expires_in, DEFAULT_EXPIRES_IN_SECS);
        assert_eq!(grant.interval, DEFAULT_INTERVAL_SECS);

        let missing_user_code = OAuthResponse::new(
            200,
            br#"{"device_code":"device-code-synthetic-02"}"#.to_vec(),
        );
        assert!(matches!(
            parse_device_code_response(missing_user_code),
            Err(AuthError::InvalidResponse(_))
        ));
    }

    #[test]
    fn parses_token_success_with_and_without_expiring_fields() {
        let response = OAuthResponse::new(
            200,
            br#"{"access_token":"ghu_synthetic01","token_type":"bearer","scope":"","expires_in":28800,"refresh_token":"ghr_synthetic01","refresh_token_expires_in":15897600}"#.to_vec(),
        );
        let TokenResponseOutcome::Success(grant) =
            parse_token_response(response, None).expect("valid token response")
        else {
            panic!("expected token success");
        };
        assert_eq!(&*grant.access_token, "ghu_synthetic01");
        assert_eq!(
            grant.refresh_token.as_deref().map(String::as_str),
            Some("ghr_synthetic01")
        );
        assert_eq!(grant.expires_in, Some(28800));
        assert_eq!(grant.refresh_token_expires_in, Some(15897600));

        let response = OAuthResponse::new(
            200,
            br#"{"access_token":"ghu_synthetic02","token_type":"bearer","scope":""}"#.to_vec(),
        );
        let TokenResponseOutcome::Success(grant) =
            parse_token_response(response, None).expect("valid token response")
        else {
            panic!("expected token success");
        };
        assert_eq!(grant.expires_in, None);
        assert!(grant.refresh_token.is_none());
        assert_eq!(grant.refresh_token_expires_in, None);
    }

    #[test]
    fn token_error_payload_is_sanitized_and_interval_preserved() {
        let response = OAuthResponse::new(
            200,
            br#"{"error":"slow_down","error_description":"wait ghu_synthetic01 Bearer secret-value","interval":10}"#.to_vec(),
        );
        let TokenResponseOutcome::OAuthError(payload) =
            parse_token_response(response, None).expect("error payload parses")
        else {
            panic!("expected oauth error payload");
        };
        assert_eq!(payload.code, "slow_down");
        assert_eq!(payload.interval, Some(10));
        let description = payload.description.expect("description present");
        assert!(!description.contains("ghu_synthetic01"));
        assert!(!description.contains("secret-value"));
        assert!(description.contains("[REDACTED]"));
    }

    #[test]
    fn rejects_invalid_json_unknown_token_type_and_non_2xx_without_body_leak() {
        assert!(matches!(
            parse_token_response(OAuthResponse::new(200, b"not json".to_vec()), None),
            Err(AuthError::InvalidResponse(_))
        ));
        assert!(matches!(
            parse_token_response(
                OAuthResponse::new(
                    200,
                    br#"{"access_token":"ghu_synthetic03","token_type":"mac"}"#.to_vec()
                ),
                None
            ),
            Err(AuthError::InvalidResponse(_))
        ));
        assert!(matches!(
            parse_token_response(OAuthResponse::new(404, b"Not Found".to_vec()), None)
                .expect("parsed"),
            TokenResponseOutcome::EndpointNotFound
        ));
        assert!(matches!(
            parse_token_response(OAuthResponse::new(400, b"raw failure".to_vec()), None)
                .expect("parsed"),
            TokenResponseOutcome::HttpRejected { status: 400 }
        ));
    }

    #[test]
    fn response_debug_hides_body() {
        let response = OAuthResponse::new(200, br#"{"access_token":"ghu_synthetic04"}"#.to_vec());
        let debug = format!("{response:?}");
        assert!(!debug.contains("ghu_synthetic04"));
        assert!(debug.contains("body_len"));
    }
}

//! Production OAuth transport over the existing #14 HTTP `Transport`.
//!
//! Device Flow endpoints are intentionally outside the read-only GitHub API
//! client, but this adapter reuses its transport abstraction, so there is no
//! second HTTP stack. Requests send only the public `client_id`, `device_code`
//! or `refresh_token`; `client_secret` is never part of the request model.

use std::sync::Arc;
use std::time::Duration;

use github_api_client::{HttpRequest, Transport};
use http::{HeaderMap, HeaderName, HeaderValue, Method};
use url::Url;
use zeroize::Zeroizing;

use crate::error::AuthError;
use crate::oauth::{
    OAuthFuture, OAuthResponse, OAuthTransport, DEVICE_CODE_GRANT_TYPE, OFFLINE_ACCESS_SCOPE,
    REFRESH_GRANT_TYPE,
};

const DEVICE_CODE_PATH: &str = "/login/device/code";
const ACCESS_TOKEN_PATH: &str = "/login/oauth/access_token";
const OAUTH_ACCEPT: &str = "application/json";
const OAUTH_FORM_CONTENT_TYPE: &str = "application/x-www-form-urlencoded";

/// HTTP adapter for GitHub Device Flow and refresh endpoints.
pub struct GitHubOAuthTransport {
    transport: Arc<dyn Transport>,
    device_code_url: Url,
    access_token_url: Url,
    user_agent: HeaderValue,
    timeout: Duration,
}

impl GitHubOAuthTransport {
    /// Build an OAuth transport from a base URL (`https://github.com` by
    /// default), a non-empty User-Agent, request timeout and #14 transport.
    pub fn new(
        oauth_base_url: &Url,
        user_agent: &str,
        timeout: Duration,
        transport: Arc<dyn Transport>,
    ) -> Result<Self, AuthError> {
        validate_oauth_base_url(oauth_base_url)?;
        if user_agent.trim().is_empty() || user_agent.chars().any(char::is_control) {
            return Err(AuthError::InvalidConfiguration(
                "user agent must be a non-empty single-line value",
            ));
        }
        let user_agent = HeaderValue::from_str(user_agent).map_err(|_| {
            AuthError::InvalidConfiguration("user agent contains invalid HTTP header characters")
        })?;
        let device_code_url = endpoint_url(oauth_base_url, DEVICE_CODE_PATH)?;
        let access_token_url = endpoint_url(oauth_base_url, ACCESS_TOKEN_PATH)?;
        Ok(Self {
            transport,
            device_code_url,
            access_token_url,
            user_agent,
            timeout,
        })
    }

    /// Device code endpoint URL (for diagnostics/tests; contains no secrets).
    pub fn device_code_url(&self) -> &Url {
        &self.device_code_url
    }

    /// Access token endpoint URL (for diagnostics/tests; contains no secrets).
    pub fn access_token_url(&self) -> &Url {
        &self.access_token_url
    }

    fn send_form(&self, url: Url, form: &[(&str, &str)]) -> OAuthFuture<'_> {
        let body = encode_form(form);
        let mut headers = HeaderMap::new();
        headers.insert(
            HeaderName::from_static("accept"),
            HeaderValue::from_static(OAUTH_ACCEPT),
        );
        headers.insert(
            HeaderName::from_static("content-type"),
            HeaderValue::from_static(OAUTH_FORM_CONTENT_TYPE),
        );
        headers.insert(
            HeaderName::from_static("user-agent"),
            self.user_agent.clone(),
        );
        let request = HttpRequest {
            method: Method::POST,
            url,
            headers,
            body: Some(body),
            timeout: self.timeout,
        };
        let transport = Arc::clone(&self.transport);
        Box::pin(async move {
            let response = transport.send(request).await?;
            let status = response.status_u16();
            Ok(OAuthResponse::new(status, response.body))
        })
    }
}

impl OAuthTransport for GitHubOAuthTransport {
    fn request_device_code<'a>(
        &'a self,
        client_id: &'a str,
        offline_access: bool,
    ) -> OAuthFuture<'a> {
        let mut form = vec![("client_id", client_id)];
        if offline_access {
            form.push(("scope", OFFLINE_ACCESS_SCOPE));
        }
        self.send_form(self.device_code_url.clone(), &form)
    }

    fn poll_access_token<'a>(
        &'a self,
        client_id: &'a str,
        device_code: &'a str,
    ) -> OAuthFuture<'a> {
        let form = [
            ("client_id", client_id),
            ("device_code", device_code),
            ("grant_type", DEVICE_CODE_GRANT_TYPE),
        ];
        self.send_form(self.access_token_url.clone(), &form)
    }

    fn refresh_access_token<'a>(
        &'a self,
        client_id: &'a str,
        refresh_token: &'a str,
    ) -> OAuthFuture<'a> {
        let form = [
            ("client_id", client_id),
            ("grant_type", REFRESH_GRANT_TYPE),
            ("refresh_token", refresh_token),
        ];
        self.send_form(self.access_token_url.clone(), &form)
    }
}

pub(crate) fn validate_oauth_base_url(base: &Url) -> Result<(), AuthError> {
    if !matches!(base.scheme(), "https" | "http") {
        return Err(AuthError::InvalidConfiguration(
            "base URL must use http or https",
        ));
    }
    if base.host_str().is_none() {
        return Err(AuthError::InvalidConfiguration(
            "base URL must include a host",
        ));
    }
    if !base.username().is_empty() || base.password().is_some() {
        return Err(AuthError::InvalidConfiguration(
            "base URL must not contain credentials",
        ));
    }
    if base.query().is_some() || base.fragment().is_some() {
        return Err(AuthError::InvalidConfiguration(
            "base URL must not contain a query or fragment",
        ));
    }
    Ok(())
}

fn endpoint_url(base: &Url, path: &str) -> Result<Url, AuthError> {
    let base = base.as_str().trim_end_matches('/');
    Url::parse(&format!("{base}{path}"))
        .map_err(|_| AuthError::InvalidConfiguration("invalid OAuth endpoint URL"))
}

fn encode_form(form: &[(&str, &str)]) -> Vec<u8> {
    let mut serializer = url::form_urlencoded::Serializer::new(String::new());
    for (key, value) in form {
        serializer.append_pair(key, value);
    }
    let encoded = Zeroizing::new(serializer.finish());
    encoded.as_bytes().to_vec()
}

impl std::fmt::Debug for GitHubOAuthTransport {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("GitHubOAuthTransport")
            .field("device_code_url", &self.device_code_url.as_str())
            .field("access_token_url", &self.access_token_url.as_str())
            .finish_non_exhaustive()
    }
}

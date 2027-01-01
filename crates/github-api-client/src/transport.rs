//! HTTP transport abstraction plus the production reqwest implementation.
//!
//! The API client is generic over [`Transport`], which makes it easy to test
//! with [`crate::mock::MockTransport`] and to run against a local mock HTTP
//! server through [`ReqwestTransport`].

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use http::{HeaderMap, HeaderName, Method, StatusCode};
use url::Url;

/// Boxed future returned by [`Transport::send`].
pub type TransportFuture<'a> =
    Pin<Box<dyn Future<Output = Result<HttpResponse, TransportError>> + Send + 'a>>;

/// A transport-level request. `Debug` intentionally hides the query string,
/// body and sensitive headers so accidental `{:?}` logging never leaks a
/// token or user search terms.
#[derive(Clone)]
pub struct HttpRequest {
    /// HTTP method. The high-level client only ever builds `GET` (REST) and
    /// `POST` (read-only GraphQL queries).
    pub method: Method,
    /// Absolute request URL.
    pub url: Url,
    /// Request headers, including `Authorization` when a token is available.
    pub headers: HeaderMap,
    /// Optional request body (GraphQL JSON only).
    pub body: Option<Vec<u8>>,
    /// Per-request timeout.
    pub timeout: Duration,
}

impl fmt::Debug for HttpRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut redacted = HeaderMap::new();
        for (name, value) in &self.headers {
            let printable = if is_sensitive_header(name) {
                "[REDACTED]".to_string()
            } else {
                value.to_str().unwrap_or("<binary>").to_string()
            };
            if let Ok(v) = http::HeaderValue::from_str(&printable) {
                redacted.append(name.clone(), v);
            }
        }
        f.debug_struct("HttpRequest")
            .field("method", &self.method)
            .field("url", &redacted_url(&self.url))
            .field("headers", &redacted)
            .field(
                "body",
                &self.body.as_ref().map(|b| format!("<{} bytes>", b.len())),
            )
            .field("timeout", &self.timeout)
            .finish()
    }
}

/// HTTP response returned by a transport.
#[derive(Clone, Debug)]
pub struct HttpResponse {
    /// Status code.
    pub status: StatusCode,
    /// Response headers.
    pub headers: HeaderMap,
    /// Raw response body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// Read a header as UTF-8 text.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).and_then(|v| v.to_str().ok())
    }

    /// Status code as `u16`.
    pub fn status_u16(&self) -> u16 {
        self.status.as_u16()
    }
}

/// Transport-level failures. The client maps these to typed [`crate::error::GitHubError`]
/// variants and retries the transient ones with bounded backoff.
#[derive(Debug, Clone, thiserror::Error)]
pub enum TransportError {
    /// Request timeout (client-side or transport-side).
    #[error("request timed out")]
    Timeout,
    /// Network failure: offline, DNS, TLS, connection reset, etc.
    #[error("network error: {message}")]
    Network {
        /// Transport error description. The client redacts known secrets
        /// before exposing it in a typed error.
        message: String,
    },
    /// Request was cancelled by the caller or client shutdown.
    #[error("request cancelled")]
    Cancelled,
    /// Other transport setup error.
    #[error("transport error: {message}")]
    Other {
        /// Error description.
        message: String,
    },
}

/// Low-level HTTP transport.
pub trait Transport: Send + Sync {
    /// Send one request. Implementations must not retry by themselves; retry
    /// policy is centralized in the API client.
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a>;
}

/// Production transport backed by `reqwest` with rustls TLS.
pub struct ReqwestTransport {
    client: reqwest::Client,
}

impl ReqwestTransport {
    /// Build a transport with a bounded redirect policy. Redirects are
    /// followed (GitHub may return 301 for renamed repositories), but
    /// reqwest strips sensitive headers on cross-origin redirects and the
    /// client validates pagination links separately.
    pub fn new() -> Result<Self, TransportError> {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::limited(5))
            .build()
            .map_err(|error| TransportError::Other {
                message: error.to_string(),
            })?;
        Ok(Self { client })
    }

    /// Wrap an already configured reqwest client.
    pub fn with_client(client: reqwest::Client) -> Self {
        Self { client }
    }
}

impl fmt::Debug for ReqwestTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ReqwestTransport").finish_non_exhaustive()
    }
}

impl Transport for ReqwestTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a> {
        Box::pin(async move {
            let mut builder = self
                .client
                .request(request.method.clone(), request.url.clone())
                .headers(request.headers.clone())
                .timeout(request.timeout);
            if let Some(body) = request.body {
                builder = builder.body(body);
            }
            let response = match builder.send().await {
                Ok(response) => response,
                Err(error) => {
                    if error.is_timeout() {
                        return Err(TransportError::Timeout);
                    }
                    let message = error.to_string();
                    let lower = message.to_ascii_lowercase();
                    if lower.contains("operation was canceled") || lower.contains("cancelled") {
                        return Err(TransportError::Cancelled);
                    }
                    return Err(TransportError::Network { message });
                }
            };
            let status = response.status();
            let headers = response.headers().clone();
            let body = response
                .bytes()
                .await
                .map_err(|error| {
                    if error.is_timeout() {
                        TransportError::Timeout
                    } else {
                        TransportError::Network {
                            message: error.to_string(),
                        }
                    }
                })?
                .to_vec();
            Ok(HttpResponse {
                status,
                headers,
                body,
            })
        })
    }
}

/// Names whose values must never appear in logs/debug output.
pub fn is_sensitive_header(name: &HeaderName) -> bool {
    matches!(
        name.as_str().to_ascii_lowercase().as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "set-cookie"
            | "x-github-token"
            | "x-access-token"
    )
}

/// URL with query and userinfo removed, safe for logs/errors.
pub(crate) fn redacted_url(url: &Url) -> String {
    let mut safe = url.clone();
    let _ = safe.set_username("");
    let _ = safe.set_password(None);
    safe.set_query(None);
    safe.set_fragment(None);
    safe.to_string()
}

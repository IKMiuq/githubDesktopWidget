//! Core GitHub API client: typed REST fetch with conditional requests,
//! bounded retries, central rate-limit accounting, and read-only GraphQL.

use std::fmt;
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode};
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use url::Url;

use crate::auth::{SecretString, TokenProvider};
use crate::cache::{cache_key, MemoryValidatorStore, ValidatorEntry, ValidatorStore};
use crate::error::{
    extract_graphql_errors, extract_rest_message, redact_text, GitHubError, GraphQlError, Result,
};
use crate::pagination::{
    parse_link_header, FetchOutcome, LinkRelations, PagePayload, Paginator, ResponseMeta,
};
use crate::query::{build_url, canonical_url_string, QueryParams};
use crate::rate_limit::{
    header_poll_interval, header_retry_after, header_u64, GraphQlRateLimit, RateLimitSnapshot,
    RateLimitTracker,
};
use crate::retry::{JitterSource, RetryPolicy, SystemJitter, SystemTimeSource, TimeSource};
use crate::transport::{
    redacted_url, HttpRequest, HttpResponse, ReqwestTransport, Transport, TransportError,
};

/// REST accept header required by the feasibility contract.
pub const REST_ACCEPT: &str = "application/vnd.github+json";
/// Default API version from the feasibility report / PRD.
pub const DEFAULT_API_VERSION: &str = "2026-03-10";
/// Default User-Agent; GitHub rejects requests without one.
pub const DEFAULT_USER_AGENT: &str =
    "github-desktop-widget-api-client/0.1 (+https://github.com/IKMiuq/githubDesktopWidget)";

/// Client configuration. All values are explicit so tests can point at a
/// local mock HTTP server and use a fake clock/retry policy.
#[derive(Debug, Clone)]
pub struct ClientConfig {
    /// GitHub REST base URL (default `https://api.github.com`).
    pub api_base_url: Url,
    /// Value sent in `X-GitHub-Api-Version` for REST requests.
    pub api_version: String,
    /// Non-empty User-Agent.
    pub user_agent: String,
    /// Timeout for REST requests.
    pub rest_timeout: Duration,
    /// Timeout for GraphQL requests.
    pub graphql_timeout: Duration,
    /// Bounded retry policy.
    pub retry: RetryPolicy,
    /// Enable ETag/Last-Modified conditional REST GETs.
    pub conditional_requests: bool,
    /// Pagination page cap (defensive, prevents infinite Link loops).
    pub max_pages: usize,
    /// Pagination item cap (defensive; a page may cross it by up to per_page).
    pub max_items: usize,
}

impl Default for ClientConfig {
    fn default() -> Self {
        Self {
            api_base_url: Url::parse("https://api.github.com").expect("valid default GitHub URL"),
            api_version: DEFAULT_API_VERSION.to_string(),
            user_agent: DEFAULT_USER_AGENT.to_string(),
            rest_timeout: Duration::from_secs(30),
            graphql_timeout: Duration::from_secs(30),
            retry: RetryPolicy::default(),
            conditional_requests: true,
            max_pages: 100,
            max_items: 10_000,
        }
    }
}

impl ClientConfig {
    /// Start from defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Override the REST base URL.
    pub fn with_api_base_url(mut self, url: Url) -> Self {
        self.api_base_url = url;
        self
    }

    /// Override the REST base URL from a string.
    pub fn with_api_base_url_str(mut self, url: &str) -> Result<Self> {
        self.api_base_url = Url::parse(url).map_err(|error| GitHubError::InvalidRequest {
            message: format!("invalid API base URL: {error}"),
        })?;
        Ok(self)
    }

    /// Override the REST API version header.
    pub fn with_api_version(mut self, version: impl Into<String>) -> Self {
        self.api_version = version.into();
        self
    }

    /// Override User-Agent (must be non-empty).
    pub fn with_user_agent(mut self, user_agent: impl Into<String>) -> Self {
        self.user_agent = user_agent.into();
        self
    }

    /// Override REST and GraphQL timeouts.
    pub fn with_timeouts(mut self, request_timeout: Duration) -> Self {
        self.rest_timeout = request_timeout;
        self.graphql_timeout = request_timeout;
        self
    }

    /// Override the retry policy.
    pub fn with_retry_policy(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// Enable/disable conditional REST requests.
    pub fn with_conditional_requests(mut self, enabled: bool) -> Self {
        self.conditional_requests = enabled;
        self
    }

    /// Override pagination caps.
    pub fn with_pagination_limits(mut self, max_pages: usize, max_items: usize) -> Self {
        self.max_pages = max_pages.max(1);
        self.max_items = max_items.max(1);
        self
    }
}

/// Injectable client dependencies (transport, token provider, caches, clock).
pub struct ClientDependencies {
    /// HTTP transport.
    pub transport: Arc<dyn Transport>,
    /// Access-token provider (already-issued token only; no Device Flow).
    pub token_provider: Arc<dyn TokenProvider>,
    /// Validator store for ETag/Last-Modified.
    pub validator_store: Arc<dyn ValidatorStore>,
    /// Wall clock and sleep primitive.
    pub time_source: Arc<dyn TimeSource>,
    /// Jitter source for backoff.
    pub jitter: Arc<dyn JitterSource>,
}

impl ClientDependencies {
    /// Build dependencies with in-memory validators, system clock and system jitter.
    pub fn new(transport: Arc<dyn Transport>, token_provider: Arc<dyn TokenProvider>) -> Self {
        Self {
            transport,
            token_provider,
            validator_store: Arc::new(MemoryValidatorStore::new()),
            time_source: Arc::new(SystemTimeSource),
            jitter: Arc::new(SystemJitter::default()),
        }
    }

    /// Use a custom validator store (for example SQLite-backed in #15).
    pub fn with_validator_store(mut self, store: Arc<dyn ValidatorStore>) -> Self {
        self.validator_store = store;
        self
    }

    /// Use a custom time source (fake clock in tests).
    pub fn with_time_source(mut self, time_source: Arc<dyn TimeSource>) -> Self {
        self.time_source = time_source;
        self
    }

    /// Use a custom jitter source (fixed jitter in tests).
    pub fn with_jitter(mut self, jitter: Arc<dyn JitterSource>) -> Self {
        self.jitter = jitter;
        self
    }
}

struct ClientInner {
    config: ClientConfig,
    transport: Arc<dyn Transport>,
    tokens: Arc<dyn TokenProvider>,
    validators: Arc<dyn ValidatorStore>,
    rate_limiter: Arc<RateLimitTracker>,
    time: Arc<dyn TimeSource>,
    jitter: Arc<dyn JitterSource>,
    shutdown: CancellationToken,
}

/// Typed, read-only GitHub API client.
///
/// The client is cheap to clone (shared `Arc` state) and cancellation-safe.
/// It only builds REST `GET` and GraphQL read-query `POST` requests; there is
/// no API for write operations, Device Flow, or Notifications.
#[derive(Clone)]
pub struct GitHubClient {
    inner: Arc<ClientInner>,
}

impl fmt::Debug for GitHubClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GitHubClient")
            .field("api_base_url", &self.inner.config.api_base_url)
            .field("api_version", &self.inner.config.api_version)
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RequestMode {
    RestGet,
    GraphQlPost,
}

struct Exchange {
    response: HttpResponse,
    meta: ResponseMeta,
    attempts: u32,
}

struct RateLimitPlan {
    wait: Duration,
    retry_at: SystemTime,
    retry_after: Option<Duration>,
    global: bool,
}

impl GitHubClient {
    /// Construct a client from explicit dependencies (no network until a
    /// request method is called).
    pub fn from_parts(config: ClientConfig, deps: ClientDependencies) -> Self {
        Self {
            inner: Arc::new(ClientInner {
                config,
                transport: deps.transport,
                tokens: deps.token_provider,
                validators: deps.validator_store,
                rate_limiter: Arc::new(RateLimitTracker::new()),
                time: deps.time_source,
                jitter: deps.jitter,
                shutdown: CancellationToken::new(),
            }),
        }
    }

    /// Construct a client with the production `reqwest` transport.
    pub fn with_reqwest(
        config: ClientConfig,
        token_provider: Arc<dyn TokenProvider>,
    ) -> Result<Self> {
        let transport = ReqwestTransport::new().map_err(|error| GitHubError::InvalidRequest {
            message: format!(
                "failed to initialize HTTP transport: {}",
                redact_text(&error.to_string(), None)
            ),
        })?;
        Ok(Self::from_parts(
            config,
            ClientDependencies::new(Arc::new(transport), token_provider),
        ))
    }

    /// Construct an anonymous (public-read only) client with reqwest.
    pub fn anonymous_with_reqwest(config: ClientConfig) -> Result<Self> {
        Self::with_reqwest(
            config,
            Arc::new(crate::auth::StaticTokenProvider::anonymous()),
        )
    }

    /// Immutable client configuration.
    pub fn config(&self) -> &ClientConfig {
        &self.inner.config
    }

    /// Shared rate-limit tracker.
    pub fn rate_limiter(&self) -> Arc<RateLimitTracker> {
        Arc::clone(&self.inner.rate_limiter)
    }

    /// Convenience accessor for a tracked resource snapshot.
    pub fn rate_limit_snapshot(&self, resource: &str) -> Option<RateLimitSnapshot> {
        self.inner.rate_limiter.snapshot(resource)
    }

    /// Shared validator store.
    pub fn validators(&self) -> Arc<dyn ValidatorStore> {
        Arc::clone(&self.inner.validators)
    }

    /// Clone this client with a different validator store while sharing the
    /// transport, token provider, rate-limit tracker, clock, jitter and
    /// shutdown token.
    ///
    /// Used by callers such as the #16 scheduler that need to stage or isolate
    /// conditional-request validator writes without affecting the shared
    /// client state until a cache transaction succeeds.
    pub fn with_validator_store(&self, validators: Arc<dyn ValidatorStore>) -> Self {
        Self {
            inner: Arc::new(ClientInner {
                config: self.inner.config.clone(),
                transport: Arc::clone(&self.inner.transport),
                tokens: Arc::clone(&self.inner.tokens),
                validators,
                rate_limiter: Arc::clone(&self.inner.rate_limiter),
                time: Arc::clone(&self.inner.time),
                jitter: Arc::clone(&self.inner.jitter),
                shutdown: self.inner.shutdown.clone(),
            }),
        }
    }

    /// Shutdown token; cancelling it aborts all future and in-flight requests.
    pub fn shutdown_token(&self) -> CancellationToken {
        self.inner.shutdown.clone()
    }

    /// Cancel all in-flight and future requests on this client.
    pub fn cancel_all(&self) {
        self.inner.shutdown.cancel();
    }

    /// True when the client shutdown token is cancelled.
    pub fn is_cancelled(&self) -> bool {
        self.inner.shutdown.is_cancelled()
    }

    /// Build a REST URL for `path` + canonical query parameters.
    pub fn url_for(&self, path: &str, params: &QueryParams) -> Url {
        build_url(&self.inner.config.api_base_url, path, params)
    }

    /// GraphQL endpoint URL (`<api_base>/graphql`).
    pub fn graphql_url(&self) -> Url {
        let base = self
            .inner
            .config
            .api_base_url
            .as_str()
            .trim_end_matches('/');
        Url::parse(&format!("{base}/graphql")).expect("valid GraphQL URL")
    }

    /// Fetch and deserialize a REST GET with ETag/Last-Modified support.
    ///
    /// Returns [`FetchOutcome::NotModified`] on 304; the caller keeps its
    /// cached body. The request is cancellable through `cancel` and the
    /// client-wide shutdown token.
    pub async fn get_json<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &QueryParams,
    ) -> Result<FetchOutcome<T>> {
        self.get_json_cancellable(path, params, None).await
    }

    /// Same as [`Self::get_json`] with an optional per-call cancellation token.
    pub async fn get_json_cancellable<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &QueryParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<T>> {
        let url = self.url_for(path, params);
        self.get_json_url_cancellable(url, cancel).await
    }

    /// Fetch a pre-built URL (used by Link pagination and internal callers).
    pub async fn get_json_url_cancellable<T: DeserializeOwned>(
        &self,
        url: Url,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<T>> {
        if !self.is_same_origin(&url) {
            return Err(GitHubError::InvalidRequest {
                message: format!(
                    "URL origin {} is not the configured API origin",
                    url.host_str().unwrap_or("unknown")
                ),
            });
        }
        let exchange = self
            .execute(RequestMode::RestGet, url.clone(), None, cancel)
            .await?;
        if exchange.meta.not_modified {
            return Ok(FetchOutcome::NotModified {
                meta: exchange.meta,
            });
        }
        let secret = self.known_secret();
        let data = serde_json::from_slice::<T>(&exchange.response.body).map_err(|error| {
            GitHubError::InvalidResponse {
                endpoint: endpoint_label(&Method::GET, &url),
                message: redact_text(&error.to_string(), secret.as_deref()),
            }
        })?;
        Ok(FetchOutcome::Modified {
            data,
            meta: exchange.meta,
        })
    }

    pub(crate) async fn get_page_conditional<T: DeserializeOwned>(
        &self,
        url: Url,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<T>> {
        self.get_json_url_cancellable(url, cancel).await
    }

    /// Create a paginator for a REST list endpoint. The first page is
    /// requested when `Paginator::next_page()` is called.
    pub fn paginate<T: DeserializeOwned + PagePayload>(
        &self,
        path: &str,
        params: &QueryParams,
    ) -> Paginator<T> {
        Paginator::new(self.clone(), self.url_for(path, params))
    }

    /// Resolve a `Link` header URL against the current page and verify that
    /// it stays on the configured API origin (prevents token leakage).
    pub(crate) fn resolve_link(&self, current: &Url, link: &str) -> Result<Option<Url>> {
        let trimmed = link.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let url = match Url::parse(trimmed) {
            Ok(url) => url,
            Err(_) => current
                .join(trimmed)
                .map_err(|_| GitHubError::InvalidResponse {
                    endpoint: endpoint_label(&Method::GET, current),
                    message: "invalid URL in Link header".to_string(),
                })?,
        };
        if !self.is_same_origin(&url) {
            return Err(GitHubError::InvalidResponse {
                endpoint: endpoint_label(&Method::GET, current),
                message: format!(
                    "Link header points to a different origin ({})",
                    url.host_str().unwrap_or("unknown")
                ),
            });
        }
        Ok(Some(url))
    }

    fn is_same_origin(&self, url: &Url) -> bool {
        let base = &self.inner.config.api_base_url;
        url.scheme().eq_ignore_ascii_case(base.scheme())
            && url.host_str().map(str::to_ascii_lowercase)
                == base.host_str().map(str::to_ascii_lowercase)
            && url.port_or_known_default() == base.port_or_known_default()
    }

    /// Execute a read-only GraphQL query.
    ///
    /// HTTP 200 responses with `errors` are never treated as complete
    /// success: partial data is returned as [`GraphQlOutcome::Partial`], and
    /// rate-limit errors become [`GitHubError::RateLimited`]. Mutations and
    /// subscriptions are rejected before any request is sent.
    pub async fn graphql_query<T: DeserializeOwned, V: serde::Serialize>(
        &self,
        query: &str,
        variables: V,
    ) -> Result<GraphQlOutcome<T>> {
        self.graphql_query_cancellable(query, variables, None).await
    }

    /// Same as [`Self::graphql_query`] with cancellation.
    pub async fn graphql_query_cancellable<T: DeserializeOwned, V: serde::Serialize>(
        &self,
        query: &str,
        variables: V,
        cancel: Option<&CancellationToken>,
    ) -> Result<GraphQlOutcome<T>> {
        validate_read_only_query(query)?;
        let secret = self.known_secret();
        let variables =
            serde_json::to_value(variables).map_err(|error| GitHubError::InvalidRequest {
                message: format!(
                    "failed to serialize GraphQL variables: {}",
                    redact_text(&error.to_string(), secret.as_deref())
                ),
            })?;
        let body = serde_json::to_vec(&json!({ "query": query, "variables": variables })).map_err(
            |error| GitHubError::InvalidRequest {
                message: format!(
                    "failed to serialize GraphQL request: {}",
                    redact_text(&error.to_string(), secret.as_deref())
                ),
            },
        )?;
        let url = self.graphql_url();
        let exchange = self
            .execute(RequestMode::GraphQlPost, url.clone(), Some(body), cancel)
            .await?;
        let endpoint = endpoint_label(&Method::POST, &url);
        let mut errors = extract_graphql_errors(&exchange.response.body);
        for error in &mut errors {
            error.message = redact_text(&error.message, secret.as_deref());
            if let Some(extensions) = &mut error.extensions {
                redact_json_value(extensions, secret.as_deref());
            }
        }
        let envelope: GraphQlEnvelope =
            serde_json::from_slice(&exchange.response.body).map_err(|error| {
                GitHubError::InvalidResponse {
                    endpoint: endpoint.clone(),
                    message: redact_text(&error.to_string(), secret.as_deref()),
                }
            })?;
        let raw_data = envelope.data;
        let now = self.inner.time.now();
        let body_rate_limit = raw_data
            .as_ref()
            .and_then(|data| data.get("rateLimit"))
            .and_then(|value| serde_json::from_value::<GraphQlRateLimit>(value.clone()).ok());
        if let Some(rate_limit) = &body_rate_limit {
            self.inner.rate_limiter.record_graphql_body(rate_limit, now);
        }
        let rate_limit_exhausted = body_rate_limit
            .as_ref()
            .map(|rl| rl.is_exhausted(now))
            .unwrap_or(false)
            || errors.iter().any(GraphQlError::is_rate_limited);
        if rate_limit_exhausted {
            let snapshot = self.inner.rate_limiter.snapshot("graphql");
            let retry_at = snapshot.as_ref().and_then(|s| s.reset_at);
            let message = if errors.is_empty() {
                "GraphQL rate limit exceeded".to_string()
            } else {
                join_messages(&errors)
            };
            return Err(GitHubError::RateLimited {
                resource: Some("graphql".to_string()),
                retry_after: None,
                retry_at,
                message,
                attempts: exchange.attempts,
            });
        }
        if !errors.is_empty() {
            let message = join_messages(&errors);
            match raw_data {
                Some(data) => match serde_json::from_value::<T>(data) {
                    Ok(typed) => {
                        return Ok(GraphQlOutcome::Partial {
                            data: Some(typed),
                            errors,
                            rate_limit: body_rate_limit,
                        })
                    }
                    Err(_) => {
                        return Ok(GraphQlOutcome::Partial {
                            data: None,
                            errors,
                            rate_limit: body_rate_limit,
                        })
                    }
                },
                None => {
                    return Err(GitHubError::GraphQl {
                        partial: false,
                        errors,
                        message,
                    })
                }
            }
        }
        let Some(data) = raw_data else {
            return Err(GitHubError::InvalidResponse {
                endpoint,
                message: "GraphQL response contained neither data nor errors".to_string(),
            });
        };
        let typed =
            serde_json::from_value::<T>(data).map_err(|error| GitHubError::InvalidResponse {
                endpoint: endpoint.clone(),
                message: redact_text(&error.to_string(), secret.as_deref()),
            })?;
        Ok(GraphQlOutcome::Complete {
            data: typed,
            rate_limit: body_rate_limit,
        })
    }

    /// Fetch the first page of a REST GET (helper for callers that do not
    /// need a paginator).
    pub async fn get_conditional<T: DeserializeOwned>(
        &self,
        path: &str,
        params: &QueryParams,
    ) -> Result<FetchOutcome<T>> {
        self.get_json(path, params).await
    }

    fn known_secret(&self) -> Option<String> {
        self.inner
            .tokens
            .token()
            .filter(|token| !token.is_empty())
            .map(|token| token.expose().to_string())
    }

    fn check_cancelled(&self, cancel: Option<&CancellationToken>) -> Result<()> {
        if self.inner.shutdown.is_cancelled()
            || cancel.map(CancellationToken::is_cancelled).unwrap_or(false)
        {
            Err(GitHubError::Cancelled)
        } else {
            Ok(())
        }
    }

    async fn sleep_cancellable(
        &self,
        duration: Duration,
        cancel: Option<&CancellationToken>,
    ) -> Result<()> {
        self.check_cancelled(cancel)?;
        if duration.is_zero() {
            return Ok(());
        }
        let sleep = self.inner.time.sleep(duration);
        tokio::pin!(sleep);
        tokio::select! {
            biased;
            _ = wait_cancelled(&self.inner.shutdown, cancel) => Err(GitHubError::Cancelled),
            _ = &mut sleep => Ok(()),
        }
    }

    async fn send_transport(
        &self,
        request: HttpRequest,
        timeout: Duration,
        cancel: Option<&CancellationToken>,
    ) -> std::result::Result<HttpResponse, TransportError> {
        let future = self.inner.transport.send(request);
        tokio::pin!(future);
        let attempt = async {
            match tokio::time::timeout(timeout, &mut future).await {
                Ok(result) => result,
                Err(_) => Err(TransportError::Timeout),
            }
        };
        tokio::select! {
            biased;
            _ = wait_cancelled(&self.inner.shutdown, cancel) => Err(TransportError::Cancelled),
            result = attempt => result,
        }
    }

    fn build_headers(
        &self,
        mode: RequestMode,
        token: Option<&SecretString>,
        validator: Option<&ValidatorEntry>,
    ) -> Result<HeaderMap> {
        let mut headers = HeaderMap::new();
        let user_agent = HeaderValue::from_str(&self.inner.config.user_agent).map_err(|_| {
            GitHubError::InvalidRequest {
                message: "User-Agent contains invalid HTTP header characters".to_string(),
            }
        })?;
        headers.insert(HeaderName::from_static("user-agent"), user_agent);
        match mode {
            RequestMode::RestGet => {
                headers.insert(
                    HeaderName::from_static("accept"),
                    HeaderValue::from_static(REST_ACCEPT),
                );
                let version =
                    HeaderValue::from_str(&self.inner.config.api_version).map_err(|_| {
                        GitHubError::InvalidRequest {
                            message: "API version contains invalid HTTP header characters"
                                .to_string(),
                        }
                    })?;
                headers.insert(HeaderName::from_static("x-github-api-version"), version);
                if let Some(validator) = validator {
                    if let Some(etag) = &validator.etag {
                        if let Ok(value) = HeaderValue::from_str(etag) {
                            headers.insert(HeaderName::from_static("if-none-match"), value);
                        }
                    }
                    if let Some(last_modified) = &validator.last_modified {
                        if let Ok(value) = HeaderValue::from_str(last_modified) {
                            headers.insert(HeaderName::from_static("if-modified-since"), value);
                        }
                    }
                }
            }
            RequestMode::GraphQlPost => {
                headers.insert(
                    HeaderName::from_static("accept"),
                    HeaderValue::from_static("application/json"),
                );
                headers.insert(
                    HeaderName::from_static("content-type"),
                    HeaderValue::from_static("application/json"),
                );
            }
        }
        if let Some(token) = token {
            if !token.is_empty() {
                let mut value = HeaderValue::from_str(&format!("Bearer {}", token.expose()))
                    .map_err(|_| GitHubError::InvalidRequest {
                        message: "access token contains invalid HTTP header characters".to_string(),
                    })?;
                value.set_sensitive(true);
                headers.insert(HeaderName::from_static("authorization"), value);
            }
        }
        Ok(headers)
    }

    async fn execute(
        &self,
        mode: RequestMode,
        url: Url,
        body: Option<Vec<u8>>,
        cancel: Option<&CancellationToken>,
    ) -> Result<Exchange> {
        let method = match mode {
            RequestMode::RestGet => Method::GET,
            RequestMode::GraphQlPost => Method::POST,
        };
        let endpoint = endpoint_label(&method, &url);
        let token = self.inner.tokens.token().filter(|token| !token.is_empty());
        if mode == RequestMode::GraphQlPost && token.is_none() {
            return Err(GitHubError::Authentication {
                endpoint,
                message: "GraphQL requests require an authenticated user token".to_string(),
            });
        }
        let authenticated = token.is_some();
        let namespace = self.inner.tokens.cache_namespace().to_string();
        let validator_key =
            if mode == RequestMode::RestGet && self.inner.config.conditional_requests {
                Some(cache_key(
                    &canonical_url_string(&url),
                    &namespace,
                    authenticated,
                ))
            } else {
                None
            };
        let cached_validator = validator_key
            .as_ref()
            .and_then(|key| self.inner.validators.get(key));
        let timeout = match mode {
            RequestMode::RestGet => self.inner.config.rest_timeout,
            RequestMode::GraphQlPost => self.inner.config.graphql_timeout,
        };
        let resource_hint = match mode {
            RequestMode::GraphQlPost => "graphql",
            RequestMode::RestGet if url.path().starts_with("/search/") => "search",
            RequestMode::RestGet => "core",
        };
        let mut rate_limit_waits = 0u8;
        let mut attempt = 0u32;

        loop {
            self.check_cancelled(cancel)?;
            let now = self.inner.time.now();
            if let Some(wait) = self.inner.rate_limiter.wait_duration(resource_hint, now) {
                if rate_limit_waits >= 2 || wait > self.inner.config.retry.max_retry_wait {
                    return Err(GitHubError::RateLimited {
                        resource: Some(resource_hint.to_string()),
                        retry_after: None,
                        retry_at: Some(add_wait(now, wait)),
                        message: "rate limit pause exceeds automatic retry window".to_string(),
                        attempts: attempt,
                    });
                }
                rate_limit_waits += 1;
                self.sleep_cancellable(wait, cancel).await?;
                continue;
            }
            let headers = self.build_headers(mode, token.as_ref(), cached_validator.as_ref())?;
            let request = HttpRequest {
                method: method.clone(),
                url: url.clone(),
                headers,
                body: body.clone(),
                timeout,
            };
            let response = match self.send_transport(request, timeout, cancel).await {
                Ok(response) => response,
                Err(TransportError::Cancelled) => return Err(GitHubError::Cancelled),
                Err(error) => {
                    let delay = self
                        .inner
                        .config
                        .retry
                        .exponential_delay(attempt, self.inner.jitter.as_ref());
                    let attempts = attempt + 1;
                    if attempt < self.inner.config.retry.max_retries
                        && delay <= self.inner.config.retry.max_retry_wait
                    {
                        self.sleep_cancellable(delay, cancel).await?;
                        attempt += 1;
                        continue;
                    }
                    let message = match &error {
                        TransportError::Timeout => "request timed out".to_string(),
                        TransportError::Network { message } | TransportError::Other { message } => {
                            redact_text(message, token.as_ref().map(SecretString::expose))
                        }
                        TransportError::Cancelled => "[cancelled]".to_string(),
                    };
                    return Err(match error {
                        TransportError::Timeout => GitHubError::Timeout { message, attempts },
                        _ => GitHubError::Network { message, attempts },
                    });
                }
            };
            let response_now = self.inner.time.now();
            let snapshot = self.inner.rate_limiter.update_from_headers(
                &response.headers,
                resource_hint,
                response_now,
            );
            let actual_resource = snapshot
                .as_ref()
                .map(|s| s.resource.clone())
                .unwrap_or_else(|| resource_hint.to_string());
            let mut meta = build_response_meta(&response, snapshot.clone(), response_now);
            let status = response.status.as_u16();
            let secret = token.as_ref().map(SecretString::expose);
            match status {
                304 if mode == RequestMode::RestGet => {
                    let mut merged = cached_validator.clone().unwrap_or_default();
                    if let Some(etag) = meta.etag.clone() {
                        merged.etag = Some(etag);
                    }
                    if let Some(last_modified) = meta.last_modified.clone() {
                        merged.last_modified = Some(last_modified);
                    }
                    if !meta.links.is_empty() {
                        merged.links = meta.links.clone();
                    }
                    if meta.poll_interval.is_some() {
                        merged.poll_interval = meta.poll_interval;
                    }
                    meta.etag = merged.etag.clone();
                    meta.last_modified = merged.last_modified.clone();
                    meta.links = merged.links.clone();
                    meta.poll_interval = merged.poll_interval;
                    meta.not_modified = true;
                    if let Some(key) = &validator_key {
                        self.inner.validators.put(key, merged);
                    }
                    return Ok(Exchange {
                        response,
                        meta,
                        attempts: attempt + 1,
                    });
                }
                200..=299 => {
                    if let Some(key) = &validator_key {
                        let entry = ValidatorEntry {
                            etag: meta.etag.clone(),
                            last_modified: meta.last_modified.clone(),
                            links: meta.links.clone(),
                            poll_interval: meta.poll_interval,
                        };
                        self.inner.validators.put(key, entry);
                    }
                    return Ok(Exchange {
                        response,
                        meta,
                        attempts: attempt + 1,
                    });
                }
                401 => {
                    let raw_message = response_error_message(&response, mode);
                    let message = redact_text(&raw_message, secret);
                    let permission_like = mode == RequestMode::GraphQlPost
                        && is_graphql_permission_message(&raw_message);
                    if permission_like {
                        return Err(GitHubError::PermissionDenied {
                            endpoint,
                            message,
                            accepted_permissions: meta_header(
                                &response,
                                "x-accepted-github-permissions",
                            )
                            .map(|value| redact_text(&value, secret)),
                        });
                    }
                    return Err(GitHubError::Authentication { endpoint, message });
                }
                403 => {
                    let raw_message = response_error_message(&response, mode);
                    let graphql_errors = if mode == RequestMode::GraphQlPost {
                        extract_graphql_errors(&response.body)
                    } else {
                        Vec::new()
                    };
                    let lower = raw_message.to_ascii_lowercase();
                    let is_rate_limit = snapshot
                        .as_ref()
                        .map(|s| s.remaining == Some(0))
                        .unwrap_or(false)
                        || meta.retry_after.is_some()
                        || graphql_errors.iter().any(GraphQlError::is_rate_limited)
                        || lower.contains("rate limit")
                        || lower.contains("secondary rate")
                        || lower.contains("abuse detection");
                    if is_rate_limit {
                        let plan = plan_rate_limit_wait(
                            &self.inner.config.retry,
                            self.inner.jitter.as_ref(),
                            response_now,
                            snapshot.as_ref(),
                            meta.retry_after,
                            attempt,
                        );
                        if plan.global {
                            self.inner.rate_limiter.block_global_until(plan.retry_at);
                        }
                        if attempt < self.inner.config.retry.max_retries
                            && plan.wait <= self.inner.config.retry.max_retry_wait
                        {
                            self.sleep_cancellable(plan.wait, cancel).await?;
                            attempt += 1;
                            continue;
                        }
                        return Err(GitHubError::RateLimited {
                            resource: Some(actual_resource),
                            retry_after: plan.retry_after,
                            retry_at: Some(plan.retry_at),
                            message: redact_text(&raw_message, secret),
                            attempts: attempt + 1,
                        });
                    }
                    return Err(GitHubError::PermissionDenied {
                        endpoint,
                        message: redact_text(&raw_message, secret),
                        accepted_permissions: meta_header(
                            &response,
                            "x-accepted-github-permissions",
                        )
                        .map(|value| redact_text(&value, secret)),
                    });
                }
                404 => {
                    if let Some(key) = &validator_key {
                        self.inner.validators.remove(key);
                    }
                    return Err(GitHubError::NotFound {
                        endpoint,
                        message: redact_text(&response_error_message(&response, mode), secret),
                    });
                }
                410 => {
                    if let Some(key) = &validator_key {
                        self.inner.validators.remove(key);
                    }
                    return Err(GitHubError::Gone {
                        endpoint,
                        message: redact_text(&response_error_message(&response, mode), secret),
                    });
                }
                400 | 422 => {
                    return Err(GitHubError::Validation {
                        endpoint,
                        status,
                        message: redact_text(&response_error_message(&response, mode), secret),
                    });
                }
                429 => {
                    let raw_message = response_error_message(&response, mode);
                    let plan = plan_rate_limit_wait(
                        &self.inner.config.retry,
                        self.inner.jitter.as_ref(),
                        response_now,
                        snapshot.as_ref(),
                        meta.retry_after,
                        attempt,
                    );
                    if plan.global {
                        self.inner.rate_limiter.block_global_until(plan.retry_at);
                    }
                    if attempt < self.inner.config.retry.max_retries
                        && plan.wait <= self.inner.config.retry.max_retry_wait
                    {
                        self.sleep_cancellable(plan.wait, cancel).await?;
                        attempt += 1;
                        continue;
                    }
                    return Err(GitHubError::RateLimited {
                        resource: Some(actual_resource),
                        retry_after: plan.retry_after,
                        retry_at: Some(plan.retry_at),
                        message: redact_text(&raw_message, secret),
                        attempts: attempt + 1,
                    });
                }
                500..=599 => {
                    let raw_message = response_error_message(&response, mode);
                    let delay = meta.retry_after.unwrap_or_else(|| {
                        self.inner
                            .config
                            .retry
                            .exponential_delay(attempt, self.inner.jitter.as_ref())
                    });
                    if attempt < self.inner.config.retry.max_retries
                        && delay <= self.inner.config.retry.max_retry_wait
                    {
                        self.sleep_cancellable(delay, cancel).await?;
                        attempt += 1;
                        continue;
                    }
                    return Err(GitHubError::Server {
                        endpoint,
                        status,
                        message: redact_text(&raw_message, secret),
                        attempts: attempt + 1,
                    });
                }
                _ => {
                    return Err(GitHubError::UnexpectedStatus {
                        endpoint,
                        status,
                        message: redact_text(&response_error_message(&response, mode), secret),
                    });
                }
            }
        }
    }
}

/// Result of a read-only GraphQL query. Partial responses are explicit and
/// must not be treated as complete success.
#[derive(Debug, Clone)]
pub enum GraphQlOutcome<T> {
    /// No GraphQL errors and data present.
    Complete {
        /// Typed data.
        data: T,
        /// `rateLimit` object from the query, if requested.
        rate_limit: Option<GraphQlRateLimit>,
    },
    /// GraphQL returned `errors` (optionally with partial/unusable data).
    Partial {
        /// Typed data when it was present and deserialized.
        data: Option<T>,
        /// Redacted GraphQL errors.
        errors: Vec<GraphQlError>,
        /// `rateLimit` object from the query, if requested.
        rate_limit: Option<GraphQlRateLimit>,
    },
}

impl<T> GraphQlOutcome<T> {
    /// True when the response was partial or had errors.
    pub fn is_partial(&self) -> bool {
        matches!(self, Self::Partial { .. })
    }

    /// Borrow data regardless of completeness.
    pub fn data(&self) -> Option<&T> {
        match self {
            Self::Complete { data, .. } => Some(data),
            Self::Partial { data, .. } => data.as_ref(),
        }
    }

    /// GraphQL errors (empty for complete responses).
    pub fn errors(&self) -> &[GraphQlError] {
        match self {
            Self::Complete { .. } => &[],
            Self::Partial { errors, .. } => errors,
        }
    }

    /// Rate-limit object from the query, if any.
    pub fn rate_limit(&self) -> Option<&GraphQlRateLimit> {
        match self {
            Self::Complete { rate_limit, .. } | Self::Partial { rate_limit, .. } => {
                rate_limit.as_ref()
            }
        }
    }
}

#[derive(serde::Deserialize)]
struct GraphQlEnvelope {
    #[serde(default)]
    data: Option<Value>,
}

async fn wait_cancelled(shutdown: &CancellationToken, extra: Option<&CancellationToken>) {
    match extra {
        Some(extra) => {
            tokio::select! {
                _ = shutdown.cancelled() => {}
                _ = extra.cancelled() => {}
            }
        }
        None => shutdown.cancelled().await,
    }
}

fn plan_rate_limit_wait(
    policy: &RetryPolicy,
    jitter: &dyn JitterSource,
    now: SystemTime,
    snapshot: Option<&RateLimitSnapshot>,
    retry_after: Option<Duration>,
    attempt: u32,
) -> RateLimitPlan {
    if let Some(duration) = retry_after {
        return RateLimitPlan {
            wait: duration,
            retry_at: add_wait(now, duration),
            retry_after: Some(duration),
            global: true,
        };
    }
    if let Some(snapshot) = snapshot {
        if let Some(duration) = snapshot.retry_after(now) {
            return RateLimitPlan {
                wait: duration,
                retry_at: add_wait(now, duration),
                retry_after: None,
                global: false,
            };
        }
    }
    let backoff = policy.exponential_delay(attempt, jitter);
    let wait = policy.secondary_rate_limit_min_wait.saturating_add(backoff);
    RateLimitPlan {
        wait,
        retry_at: add_wait(now, wait),
        retry_after: None,
        global: true,
    }
}

/// Add a wait duration without panicking on pathological clock/header values.
fn add_wait(now: SystemTime, duration: Duration) -> SystemTime {
    now.checked_add(duration)
        .unwrap_or_else(|| now + Duration::from_secs(86_400))
}

fn build_response_meta(
    response: &HttpResponse,
    snapshot: Option<RateLimitSnapshot>,
    now: SystemTime,
) -> ResponseMeta {
    let links = meta_header(response, "link")
        .map(|value| parse_link_header(&value))
        .unwrap_or_default();
    ResponseMeta {
        status: response.status_u16(),
        etag: meta_header(response, "etag"),
        last_modified: meta_header(response, "last-modified"),
        poll_interval: header_poll_interval(&response.headers),
        links,
        retry_after: header_retry_after(&response.headers, now),
        rate_limit: snapshot,
        api_version_selected: meta_header(response, "x-github-api-version-selected"),
        request_id: meta_header(response, "x-github-request-id"),
        not_modified: false,
    }
}

fn meta_header(response: &HttpResponse, name: &str) -> Option<String> {
    response
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

fn endpoint_label(method: &Method, url: &Url) -> String {
    format!("{method} {}", redacted_url(url))
}

fn response_error_message(response: &HttpResponse, mode: RequestMode) -> String {
    if mode == RequestMode::GraphQlPost {
        let errors = extract_graphql_errors(&response.body);
        if !errors.is_empty() {
            return join_messages(&errors);
        }
    }
    if let Some(message) = extract_rest_message(&response.body) {
        return message;
    }
    response
        .status
        .canonical_reason()
        .unwrap_or("request failed")
        .to_string()
}

fn join_messages(errors: &[GraphQlError]) -> String {
    errors
        .iter()
        .map(|error| error.message.as_str())
        .collect::<Vec<_>>()
        .join("; ")
}

fn is_graphql_permission_message(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("not accessible")
        || lower.contains("insufficient")
        || lower.contains("permission")
        || lower.contains("forbidden")
}

fn redact_json_value(value: &mut Value, secret: Option<&str>) {
    match value {
        Value::String(text) => {
            *text = redact_text(text, secret);
        }
        Value::Array(items) => {
            for item in items {
                redact_json_value(item, secret);
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                redact_json_value(item, secret);
            }
        }
        _ => {}
    }
}

/// Reject mutations/subscriptions before any network request is made.
fn validate_read_only_query(query: &str) -> Result<()> {
    if query.trim().is_empty() {
        return Err(GitHubError::InvalidRequest {
            message: "GraphQL query must not be empty".to_string(),
        });
    }
    let chars: Vec<char> = query.chars().collect();
    let mut index = 0;
    let mut word = String::new();
    let flush_word = |word: &mut String| -> Result<()> {
        if !word.is_empty() {
            let lower = word.to_ascii_lowercase();
            if lower == "mutation" || lower == "subscription" {
                return Err(GitHubError::InvalidRequest {
                    message:
                        "only read-only GraphQL queries are allowed (no mutations or subscriptions)"
                            .to_string(),
                });
            }
            word.clear();
        }
        Ok(())
    };
    while index < chars.len() {
        let ch = chars[index];
        match ch {
            '#' => {
                flush_word(&mut word)?;
                while index < chars.len() && chars[index] != '\n' {
                    index += 1;
                }
            }
            '"' => {
                flush_word(&mut word)?;
                if index + 2 < chars.len() && chars[index + 1] == '"' && chars[index + 2] == '"' {
                    index += 3;
                    while index + 2 < chars.len() {
                        if chars[index] == '"' && chars[index + 1] == '"' && chars[index + 2] == '"'
                        {
                            index += 3;
                            break;
                        }
                        if chars[index] == '\\' {
                            index += 2;
                        } else {
                            index += 1;
                        }
                    }
                } else {
                    index += 1;
                    while index < chars.len() {
                        if chars[index] == '\\' {
                            index += 2;
                        } else if chars[index] == '"' {
                            index += 1;
                            break;
                        } else {
                            index += 1;
                        }
                    }
                }
            }
            c if c.is_ascii_alphabetic() || c == '_' => {
                word.push(c);
                index += 1;
            }
            _ => {
                flush_word(&mut word)?;
                index += 1;
            }
        }
    }
    flush_word(&mut word)?;
    Ok(())
}

/// Convenience helper for header values from raw `HeaderMap` (used by tests).
pub fn header_value(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::to_string)
}

/// Read `x-ratelimit-resource` raw value; helper for callers.
pub fn rate_limit_resource_header(headers: &HeaderMap) -> Option<String> {
    header_value(headers, "x-ratelimit-resource")
}

/// Read a numeric rate-limit header; helper for callers.
pub fn rate_limit_numeric_header(headers: &HeaderMap, name: &str) -> Option<u64> {
    header_u64(headers, name)
}

/// Read parsed `Link` relations from a response header map.
pub fn link_relations_from_headers(headers: &HeaderMap) -> LinkRelations {
    header_value(headers, "link")
        .map(|value| parse_link_header(&value))
        .unwrap_or_default()
}

/// Read `Retry-After` from a response header map.
pub fn retry_after_from_headers(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    header_retry_after(headers, now)
}

/// Read `X-Poll-Interval` from a response header map.
pub fn poll_interval_from_headers(headers: &HeaderMap) -> Option<Duration> {
    header_poll_interval(headers)
}

/// Re-export so callers can name HTTP statuses without adding `http`.
pub type HttpStatusCode = StatusCode;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_mutations_and_subscriptions() {
        assert!(validate_read_only_query("mutation { createIssue { id } }").is_err());
        assert!(validate_read_only_query("subscription { x }").is_err());
        assert!(validate_read_only_query("query { viewer { login } }").is_ok());
        assert!(validate_read_only_query("{ viewer { login } }").is_ok());
        assert!(validate_read_only_query("query { search(q: \"mutation\") { x } }").is_ok());
        assert!(validate_read_only_query("query { x } # mutation comment").is_ok());
        assert!(validate_read_only_query("   ").is_err());
    }
}

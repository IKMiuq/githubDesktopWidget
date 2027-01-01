//! AuthService: GitHub App Device Flow, refresh single-flight, re-auth and
//! Disconnect, reusing #12 `SecretStore` and #14 `GitHubClient`.

use std::fmt;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, UNIX_EPOCH};

use github_api_client::{
    ClientConfig, ClientDependencies, FetchOutcome, GitHubClient, GitHubError, GitHubUser,
    JitterSource, ReqwestTransport, SecretString, StaticTokenProvider, SystemJitter,
    SystemTimeSource, TimeSource, TokenProvider, Transport, TransportError,
};
use secure_credentials::{GitHubCredentials, SecretStore, SecretStoreError};
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use url::Url;
use zeroize::Zeroizing;

use crate::error::{AuthError, AuthErrorKind, ReauthReason};
use crate::http::{validate_oauth_base_url, GitHubOAuthTransport};
use crate::oauth::{
    parse_device_code_response, parse_token_response, sanitize_text, OAuthErrorPayload,
    OAuthResponse, OAuthTransport, TokenGrant, TokenResponseOutcome, SLOW_DOWN_INCREMENT_SECS,
};
use crate::state::{
    AuthAccount, AuthState, AuthStatus, DeviceFlowPrompt, OFFICIAL_VERIFICATION_URI,
};

/// Public auth configuration. It intentionally has no `client_secret` field.
#[derive(Debug, Clone)]
pub struct AuthConfig {
    /// Public GitHub App Client ID (not the App ID).
    pub client_id: String,
    /// OAuth base URL (`https://github.com` by default; overridable in tests).
    pub oauth_base_url: Url,
    /// Optional `scope=offline_access` to request expiring tokens when App
    /// expiry is disabled. It does not add permissions.
    pub request_offline_access: bool,
    /// Refresh access tokens this long before `expires_at` (default 60s).
    pub refresh_skew: Duration,
    /// Existing #14 API client configuration used for `GET /user`.
    pub api: ClientConfig,
}

impl AuthConfig {
    /// Create config with the public Client ID and production defaults.
    pub fn new(client_id: impl Into<String>) -> Self {
        Self {
            client_id: client_id.into(),
            oauth_base_url: Url::parse("https://github.com").expect("valid GitHub OAuth URL"),
            request_offline_access: false,
            refresh_skew: Duration::from_secs(60),
            api: ClientConfig::default(),
        }
    }

    /// Override the OAuth base URL (used for mock servers/tests).
    pub fn with_oauth_base_url(mut self, url: Url) -> Self {
        self.oauth_base_url = url;
        self
    }

    /// Override the OAuth base URL from a string.
    pub fn with_oauth_base_url_str(mut self, url: &str) -> Result<Self, AuthError> {
        self.oauth_base_url = Url::parse(url)
            .map_err(|_| AuthError::InvalidConfiguration("OAuth base URL is not a valid URL"))?;
        Ok(self)
    }

    /// Use an explicit #14 API client configuration for user verification.
    pub fn with_api_config(mut self, api: ClientConfig) -> Self {
        self.api = api;
        self
    }

    /// Override the REST API base URL used by user verification.
    pub fn with_api_base_url_str(mut self, url: &str) -> Result<Self, AuthError> {
        let parsed = Url::parse(url)
            .map_err(|_| AuthError::InvalidConfiguration("API base URL is not a valid URL"))?;
        self.api = self.api.with_api_base_url(parsed);
        Ok(self)
    }

    /// Enable/disable optional `scope=offline_access`.
    pub fn with_offline_access(mut self, enabled: bool) -> Self {
        self.request_offline_access = enabled;
        self
    }

    /// Set the refresh skew before access-token expiry.
    pub fn with_refresh_skew(mut self, skew: Duration) -> Self {
        self.refresh_skew = skew;
        self
    }

    fn validate(&self) -> Result<(), AuthError> {
        if self.client_id.trim().is_empty()
            || self.client_id.chars().any(char::is_control)
            || self.client_id.chars().any(char::is_whitespace)
        {
            return Err(AuthError::InvalidConfiguration(
                "public client_id must be non-empty and must not contain whitespace",
            ));
        }
        if self.api.user_agent.trim().is_empty()
            || self.api.user_agent.chars().any(char::is_control)
        {
            return Err(AuthError::InvalidConfiguration(
                "user agent must be a non-empty single-line value",
            ));
        }
        if self.api.rest_timeout.is_zero() {
            return Err(AuthError::InvalidConfiguration(
                "request timeout must be greater than zero",
            ));
        }
        validate_oauth_base_url(&self.oauth_base_url)?;
        validate_oauth_base_url(&self.api.api_base_url)?;
        Ok(())
    }
}

/// Injectable auth dependencies (transport, secret store, clock, jitter).
pub struct AuthDependencies {
    /// OAuth transport (production adapter over #14 `Transport` or a fake).
    pub oauth_transport: Arc<dyn OAuthTransport>,
    /// Existing #12 credential store.
    pub secret_store: Arc<dyn SecretStore>,
    /// Existing #14 transport used for authorized-user verification.
    pub api_transport: Arc<dyn Transport>,
    /// Clock/sleep source shared by OAuth polling and the API client.
    pub time_source: Arc<dyn TimeSource>,
    /// Jitter source for bounded backoff.
    pub jitter: Arc<dyn JitterSource>,
}

impl AuthDependencies {
    /// Build dependencies with system clock and jitter.
    pub fn new(
        oauth_transport: Arc<dyn OAuthTransport>,
        secret_store: Arc<dyn SecretStore>,
        api_transport: Arc<dyn Transport>,
    ) -> Self {
        Self {
            oauth_transport,
            secret_store,
            api_transport,
            time_source: Arc::new(SystemTimeSource),
            jitter: Arc::new(SystemJitter::default()),
        }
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

struct PendingFlow {
    flow_id: u64,
    device_code: Arc<Zeroizing<String>>,
    prompt: DeviceFlowPrompt,
    expires_at_unix: u64,
    interval: Duration,
    cancel: CancellationToken,
}

struct RuntimeState {
    account: Option<AuthAccount>,
    credentials: Option<GitHubCredentials>,
    pending: Option<PendingFlow>,
    reauth_required: bool,
    reauth_reason: Option<ReauthReason>,
    last_error: Option<AuthErrorKind>,
    next_flow_id: u64,
    start_cancel: Option<CancellationToken>,
    refresh_cancel: Option<CancellationToken>,
}

#[derive(Clone)]
pub struct AuthService {
    inner: Arc<AuthInner>,
}

struct AuthInner {
    config: AuthConfig,
    oauth: Arc<dyn OAuthTransport>,
    store: Arc<dyn SecretStore>,
    api_transport: Arc<dyn Transport>,
    time: Arc<dyn TimeSource>,
    jitter: Arc<dyn JitterSource>,
    runtime: Mutex<RuntimeState>,
    start_gate: AsyncMutex<()>,
    poll_gate: AsyncMutex<()>,
    refresh_gate: AsyncMutex<()>,
}

impl fmt::Debug for AuthService {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthService")
            .field("client_id", &self.inner.config.client_id)
            .field("status", &self.status())
            .finish_non_exhaustive()
    }
}

impl AuthService {
    /// Construct a service with explicit dependencies and configuration.
    pub fn from_parts(
        config: AuthConfig,
        dependencies: AuthDependencies,
    ) -> Result<Self, AuthError> {
        config.validate()?;
        Ok(Self {
            inner: Arc::new(AuthInner {
                config,
                oauth: dependencies.oauth_transport,
                store: dependencies.secret_store,
                api_transport: dependencies.api_transport,
                time: dependencies.time_source,
                jitter: dependencies.jitter,
                runtime: Mutex::new(RuntimeState {
                    account: None,
                    credentials: None,
                    pending: None,
                    reauth_required: false,
                    reauth_reason: None,
                    last_error: None,
                    next_flow_id: 1,
                    start_cancel: None,
                    refresh_cancel: None,
                }),
                start_gate: AsyncMutex::new(()),
                poll_gate: AsyncMutex::new(()),
                refresh_gate: AsyncMutex::new(()),
            }),
        })
    }

    /// Construct using the existing #14 transport for both OAuth endpoints and
    /// authenticated-user verification, with system time/jitter.
    pub fn from_http(
        config: AuthConfig,
        transport: Arc<dyn Transport>,
        secret_store: Arc<dyn SecretStore>,
    ) -> Result<Self, AuthError> {
        Self::from_http_with_time(
            config,
            transport,
            secret_store,
            Arc::new(SystemTimeSource),
            Arc::new(SystemJitter::default()),
        )
    }

    /// Same as [`Self::from_http`] with injectable clock/jitter (tests).
    pub fn from_http_with_time(
        config: AuthConfig,
        transport: Arc<dyn Transport>,
        secret_store: Arc<dyn SecretStore>,
        time_source: Arc<dyn TimeSource>,
        jitter: Arc<dyn JitterSource>,
    ) -> Result<Self, AuthError> {
        config.validate()?;
        let timeout = config.api.rest_timeout;
        let oauth = Arc::new(GitHubOAuthTransport::new(
            &config.oauth_base_url,
            &config.api.user_agent,
            timeout,
            Arc::clone(&transport),
        )?);
        let dependencies = AuthDependencies::new(oauth, secret_store, transport)
            .with_time_source(time_source)
            .with_jitter(jitter);
        Self::from_parts(config, dependencies)
    }

    /// Construct production service with the existing reqwest transport.
    pub fn with_reqwest(
        config: AuthConfig,
        secret_store: Arc<dyn SecretStore>,
    ) -> Result<Self, AuthError> {
        let transport = Arc::new(ReqwestTransport::new().map_err(|error| {
            AuthError::Internal(match error {
                TransportError::Other { .. } => "failed to initialize HTTP transport",
                TransportError::Network { .. } => "failed to initialize HTTP transport",
                TransportError::Timeout => "failed to initialize HTTP transport",
                TransportError::Cancelled => "failed to initialize HTTP transport",
            })
        })?);
        Self::from_http(config, transport, secret_store)
    }

    /// Current non-secret auth status.
    pub fn status(&self) -> AuthStatus {
        let runtime = self.runtime();
        let state = if let Some(pending) = &runtime.pending {
            AuthState::Authorizing {
                prompt: pending.prompt.clone(),
            }
        } else if runtime.reauth_required {
            AuthState::ReauthRequired {
                account: runtime.account.clone(),
            }
        } else if runtime.credentials.is_some() {
            let account = runtime.account.clone().unwrap_or(AuthAccount {
                account_id: runtime
                    .credentials
                    .as_ref()
                    .map(GitHubCredentials::account_id)
                    .unwrap_or(0),
                login: None,
            });
            AuthState::Connected { account }
        } else {
            AuthState::Disconnected
        };
        AuthStatus {
            state,
            last_error: runtime.last_error,
        }
    }

    /// Return a `TokenProvider` for the active account (never exposes tokens
    /// through status/DTOs). Returns `None` when disconnected/reauth-required.
    pub fn token_provider(&self) -> Option<AuthTokenProvider> {
        let runtime = self.runtime();
        if runtime.reauth_required {
            return None;
        }
        let credentials = runtime.credentials.as_ref()?;
        let account_id = runtime
            .account
            .as_ref()
            .map(|account| account.account_id)
            .unwrap_or_else(|| credentials.account_id());
        Some(AuthTokenProvider {
            inner: Arc::clone(&self.inner),
            namespace: format!("account-{account_id}"),
        })
    }

    /// Start Device Flow (`POST /login/device/code`).
    ///
    /// Returns only public prompt fields (user code and official verification
    /// URL); `device_code` stays in zeroized memory and is never returned.
    pub async fn start_device_flow(&self) -> Result<DeviceFlowPrompt, AuthError> {
        let _gate = self
            .inner
            .start_gate
            .try_lock()
            .map_err(|_| AuthError::InProgress)?;
        {
            let runtime = self.runtime();
            if runtime.pending.is_some() {
                return Err(AuthError::InProgress);
            }
        }

        let cancel = CancellationToken::new();
        {
            let mut runtime = self.runtime();
            runtime.start_cancel = Some(cancel.clone());
            runtime.last_error = None;
        }

        let client_id = self.inner.config.client_id.clone();
        let offline_access = self.inner.config.request_offline_access;
        let future = self
            .inner
            .oauth
            .request_device_code(&client_id, offline_access);
        let response = await_cancellable(future, &cancel).await;

        {
            let mut runtime = self.runtime();
            runtime.start_cancel = None;
        }

        let response = match response {
            Err(AuthError::Cancelled) => return Err(AuthError::Cancelled),
            Err(error) => {
                self.record_error(error.kind());
                return Err(error);
            }
            Ok(Err(error)) => {
                if cancel.is_cancelled() {
                    return Err(AuthError::Cancelled);
                }
                let error = map_transport_error("device code endpoint", &error, 1, None);
                self.record_error(error.kind());
                return Err(error);
            }
            Ok(Ok(response)) => response,
        };
        if cancel.is_cancelled() {
            return Err(AuthError::Cancelled);
        }

        let grant = match parse_device_code_response(response) {
            Ok(grant) => grant,
            Err(error) => {
                if cancel.is_cancelled() {
                    return Err(AuthError::Cancelled);
                }
                self.record_error(error.kind());
                return Err(error);
            }
        };

        let now = unix_now(self.inner.time.as_ref());
        let expires_at_unix = now.saturating_add(grant.expires_in);
        let interval = Duration::from_secs(grant.interval);
        let prompt = DeviceFlowPrompt {
            user_code: grant.user_code,
            verification_uri: OFFICIAL_VERIFICATION_URI.to_string(),
            expires_in: grant.expires_in,
            interval_secs: grant.interval,
        };

        let mut runtime = self.runtime();
        if cancel.is_cancelled() {
            return Err(AuthError::Cancelled);
        }
        let flow_id = runtime.next_flow_id;
        runtime.next_flow_id = runtime.next_flow_id.wrapping_add(1);
        runtime.pending = Some(PendingFlow {
            flow_id,
            device_code: Arc::new(grant.device_code),
            prompt: prompt.clone(),
            expires_at_unix,
            interval,
            cancel,
        });
        runtime.last_error = None;
        Ok(prompt)
    }

    /// Drive the active Device Flow polling loop until terminal outcome.
    ///
    /// Enforces a single in-flight poll, interval/slow_down (+5s), expiry and
    /// bounded network/5xx retry within `expires_in`, cancellation, user
    /// verification via `GitHubClient::get_authenticated_user`, and storage
    /// through the existing `SecretStore`.
    pub async fn poll(&self) -> Result<AuthAccount, AuthError> {
        let _gate = self
            .inner
            .poll_gate
            .try_lock()
            .map_err(|_| AuthError::InProgress)?;

        let (flow_id, cancel, device_code, mut interval, expires_at_unix) = {
            let runtime = self.runtime();
            let Some(pending) = &runtime.pending else {
                return Err(AuthError::NoActiveFlow);
            };
            (
                pending.flow_id,
                pending.cancel.clone(),
                Arc::clone(&pending.device_code),
                pending.interval,
                pending.expires_at_unix,
            )
        };
        let client_id = self.inner.config.client_id.clone();
        let mut transient_failures = 0u32;

        loop {
            self.ensure_flow_active(flow_id, &cancel)?;
            let now = unix_now(self.inner.time.as_ref());
            if now >= expires_at_unix {
                return Err(self.fail_flow(flow_id, AuthError::ExpiredToken));
            }

            let future = self
                .inner
                .oauth
                .poll_access_token(&client_id, device_code.as_str());
            let response = match await_cancellable(future, &cancel).await {
                Ok(result) => result,
                Err(AuthError::Cancelled) => return Err(AuthError::Cancelled),
                Err(error) => return Err(error),
            };

            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    if matches!(error, TransportError::Cancelled) || cancel.is_cancelled() {
                        self.fail_flow(flow_id, AuthError::Cancelled);
                        return Err(AuthError::Cancelled);
                    }
                    transient_failures = transient_failures.saturating_add(1);
                    if transient_failures > self.inner.config.api.retry.max_retries {
                        let error = map_transport_error(
                            "token endpoint",
                            &error,
                            transient_failures,
                            Some(device_code.as_str()),
                        );
                        return Err(self.fail_flow(flow_id, error));
                    }
                    let delay = self
                        .inner
                        .config
                        .api
                        .retry
                        .exponential_delay(transient_failures - 1, self.inner.jitter.as_ref());
                    self.sleep_with_flow(flow_id, &cancel, delay, expires_at_unix)
                        .await?;
                    continue;
                }
            };

            let status = response.status();
            if (500..=599).contains(&status) || status == 429 {
                transient_failures = transient_failures.saturating_add(1);
                if transient_failures > self.inner.config.api.retry.max_retries {
                    let error = AuthError::Server {
                        status,
                        message: format!("token endpoint returned HTTP {status}"),
                        attempts: transient_failures,
                    };
                    return Err(self.fail_flow(flow_id, error));
                }
                let delay = self
                    .inner
                    .config
                    .api
                    .retry
                    .exponential_delay(transient_failures - 1, self.inner.jitter.as_ref());
                self.sleep_with_flow(flow_id, &cancel, delay, expires_at_unix)
                    .await?;
                continue;
            }

            let outcome = match parse_token_response(response, Some(device_code.as_str())) {
                Ok(outcome) => outcome,
                Err(error) => return Err(self.fail_flow(flow_id, error)),
            };

            match outcome {
                TokenResponseOutcome::Success(grant) => {
                    return self.complete_device_flow(flow_id, &cancel, grant).await;
                }
                TokenResponseOutcome::OAuthError(payload) => match payload.code.as_str() {
                    "authorization_pending" => {
                        transient_failures = 0;
                        self.sleep_with_flow(flow_id, &cancel, interval, expires_at_unix)
                            .await?;
                    }
                    "slow_down" => {
                        transient_failures = 0;
                        let mut next = interval + Duration::from_secs(SLOW_DOWN_INCREMENT_SECS);
                        if let Some(server_interval) = payload.interval.filter(|value| *value > 0) {
                            let server = Duration::from_secs(server_interval);
                            if server > next {
                                next = server;
                            }
                        }
                        interval = next;
                        self.update_prompt_interval(flow_id, interval.as_secs());
                        self.sleep_with_flow(flow_id, &cancel, interval, expires_at_unix)
                            .await?;
                    }
                    _ => {
                        let error = oauth_error_to_auth_error(payload);
                        return Err(self.fail_flow(flow_id, error));
                    }
                },
                TokenResponseOutcome::HttpRejected { status } => {
                    let error = if status == 404 {
                        AuthError::EndpointNotFound
                    } else {
                        AuthError::InvalidResponse(format!("token endpoint returned HTTP {status}"))
                    };
                    return Err(self.fail_flow(flow_id, error));
                }
                TokenResponseOutcome::EndpointNotFound => {
                    return Err(self.fail_flow(flow_id, AuthError::EndpointNotFound));
                }
            }
        }
    }

    /// Cancel pending Device Flow/start/poll operations and timers.
    pub fn cancel(&self) {
        let mut runtime = self.runtime();
        runtime.last_error = None;
        if let Some(pending) = runtime.pending.take() {
            pending.cancel.cancel();
        }
        if let Some(start) = runtime.start_cancel.take() {
            start.cancel();
        }
    }

    /// Ensure the access token is fresh, refreshing single-flight when it is
    /// expired/within skew. Does not use `client_secret`.
    pub async fn ensure_fresh_token(&self) -> Result<(), AuthError> {
        self.refresh_once(false).await
    }

    /// Force a single refresh attempt after an API 401 (revoked/expired token).
    /// If the refresh fails terminally, state becomes `ReauthRequired`.
    pub async fn refresh_after_unauthorized(&self) -> Result<(), AuthError> {
        self.refresh_once(true).await
    }

    /// Explicit Disconnect: stops pending auth work, removes credentials from
    /// the OS secret store and clears in-memory tokens. Returns the account
    /// metadata so the shell/cache layer can delete account-scoped local data
    /// (cache/settings are preserved until this call). No app-side revoke
    /// endpoint is called.
    pub async fn disconnect(&self) -> Result<Option<AuthAccount>, AuthError> {
        {
            let mut runtime = self.runtime();
            runtime.last_error = None;
            if let Some(pending) = runtime.pending.take() {
                pending.cancel.cancel();
            }
            if let Some(start) = runtime.start_cancel.take() {
                start.cancel();
            }
            if let Some(refresh) = runtime.refresh_cancel.take() {
                refresh.cancel();
            }
            drop(runtime.credentials.take());
            runtime.reauth_required = false;
            runtime.reauth_reason = None;
        }

        let account = self.runtime().account.clone();
        let Some(account) = account else {
            return Ok(None);
        };

        let store = Arc::clone(&self.inner.store);
        let account_id = account.account_id;
        let result = tokio::task::spawn_blocking(move || store.delete(account_id))
            .await
            .map_err(|_| AuthError::Internal("credential deletion task failed"))?;
        match result {
            Ok(()) => {
                let mut runtime = self.runtime();
                if runtime
                    .account
                    .as_ref()
                    .is_some_and(|current| current.account_id == account_id)
                {
                    runtime.account = None;
                }
                Ok(Some(account))
            }
            Err(error) => {
                let error = AuthError::SecretStore(error);
                self.record_error(error.kind());
                Err(error)
            }
        }
    }

    /// Restore a previously connected account on startup by loading its
    /// credentials from the existing `SecretStore` (keyed by numeric user id).
    ///
    /// Device Flow pending state is intentionally not persisted across
    /// restarts. `cached_login` comes from the non-secret account directory
    /// (#15 cache/shell) and is optional.
    pub async fn restore_account(
        &self,
        account_id: u64,
        cached_login: Option<String>,
    ) -> Result<bool, AuthError> {
        let store = Arc::clone(&self.inner.store);
        let loaded = tokio::task::spawn_blocking(move || store.load(account_id))
            .await
            .map_err(|_| AuthError::Internal("credential load task failed"))?;
        match loaded {
            Ok(Some(credentials)) => {
                if credentials.account_id() != account_id {
                    let error = AuthError::SecretStore(SecretStoreError::AccountMismatch);
                    self.record_error(error.kind());
                    return Err(error);
                }
                let login = cached_login.filter(|value| {
                    !value.trim().is_empty() && !value.chars().any(char::is_control)
                });
                let mut runtime = self.runtime();
                runtime.account = Some(AuthAccount { account_id, login });
                runtime.credentials = Some(credentials);
                runtime.reauth_required = false;
                runtime.reauth_reason = None;
                runtime.last_error = None;
                Ok(true)
            }
            Ok(None) => Ok(false),
            Err(error) => {
                let error = AuthError::SecretStore(error);
                self.record_error(error.kind());
                Err(error)
            }
        }
    }

    fn runtime(&self) -> MutexGuard<'_, RuntimeState> {
        self.inner
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn record_error(&self, kind: AuthErrorKind) {
        let mut runtime = self.runtime();
        runtime.last_error = Some(kind);
    }

    fn ensure_flow_active(
        &self,
        flow_id: u64,
        cancel: &CancellationToken,
    ) -> Result<(), AuthError> {
        if cancel.is_cancelled() {
            return Err(AuthError::Cancelled);
        }
        let runtime = self.runtime();
        let active = runtime
            .pending
            .as_ref()
            .is_some_and(|pending| pending.flow_id == flow_id);
        if active {
            Ok(())
        } else if cancel.is_cancelled() {
            Err(AuthError::Cancelled)
        } else {
            Err(AuthError::NoActiveFlow)
        }
    }

    fn fail_flow(&self, flow_id: u64, error: AuthError) -> AuthError {
        let mut runtime = self.runtime();
        if runtime
            .pending
            .as_ref()
            .is_some_and(|pending| pending.flow_id == flow_id)
        {
            runtime.pending = None;
        }
        if !matches!(error, AuthError::Cancelled) {
            runtime.last_error = Some(error.kind());
        }
        error
    }

    fn update_prompt_interval(&self, flow_id: u64, interval_secs: u64) {
        let mut runtime = self.runtime();
        if let Some(pending) = runtime.pending.as_mut() {
            if pending.flow_id == flow_id {
                pending.interval = Duration::from_secs(interval_secs.max(1));
                pending.prompt.interval_secs = interval_secs.max(1);
            }
        }
    }

    async fn sleep_with_flow(
        &self,
        flow_id: u64,
        cancel: &CancellationToken,
        delay: Duration,
        expires_at_unix: u64,
    ) -> Result<(), AuthError> {
        self.ensure_flow_active(flow_id, cancel)?;
        let now = unix_now(self.inner.time.as_ref());
        if now >= expires_at_unix {
            return Err(self.fail_flow(flow_id, AuthError::ExpiredToken));
        }
        let remaining = Duration::from_secs(expires_at_unix.saturating_sub(now));
        let sleep_for = delay.min(remaining);
        if !sleep_for.is_zero() {
            sleep_or_cancel(self.inner.time.as_ref(), cancel, sleep_for).await?;
        }
        self.ensure_flow_active(flow_id, cancel)?;
        let now = unix_now(self.inner.time.as_ref());
        if now >= expires_at_unix {
            return Err(self.fail_flow(flow_id, AuthError::ExpiredToken));
        }
        Ok(())
    }

    async fn complete_device_flow(
        &self,
        flow_id: u64,
        cancel: &CancellationToken,
        grant: TokenGrant,
    ) -> Result<AuthAccount, AuthError> {
        self.ensure_flow_active(flow_id, cancel)?;
        let now = unix_now(self.inner.time.as_ref());
        let access_token = grant.access_token;

        let user = match self.verify_user(&access_token, cancel).await {
            Ok(user) => user,
            Err(AuthError::Cancelled) => return Err(AuthError::Cancelled),
            Err(error) => return Err(self.fail_flow(flow_id, error)),
        };
        if cancel.is_cancelled() {
            return Err(AuthError::Cancelled);
        }

        let expires_at = grant.expires_in.map(|secs| now.saturating_add(secs));
        let refresh_expires_at = grant.refresh_token.as_ref().and_then(|_| {
            grant
                .refresh_token_expires_in
                .map(|secs| now.saturating_add(secs))
        });
        let credentials = GitHubCredentials::new(
            user.id,
            access_token.as_str().to_owned(),
            grant
                .refresh_token
                .as_ref()
                .map(|token| token.as_str().to_owned()),
            expires_at,
            refresh_expires_at,
        )
        .map_err(|_| {
            self.fail_flow(
                flow_id,
                AuthError::InvalidResponse(
                    "verified GitHub credentials failed validation".to_string(),
                ),
            )
        })?;
        if cancel.is_cancelled() || !self_flow_active(self.inner.as_ref(), flow_id) {
            return Err(AuthError::Cancelled);
        }
        let credentials = match store_credentials(Arc::clone(&self.inner.store), credentials).await
        {
            Ok(credentials) => credentials,
            Err(error) => return Err(self.fail_flow(flow_id, error)),
        };

        let account = AuthAccount {
            account_id: user.id,
            login: Some(user.login),
        };
        let committed = {
            let mut runtime = self.runtime();
            let still_active = runtime
                .pending
                .as_ref()
                .is_some_and(|pending| pending.flow_id == flow_id);
            // If Disconnect/cancel cleared the flow while the keychain write was
            // in flight, do not resurrect state (unless an existing connected
            // session remained, which means a late cancel of re-auth).
            if still_active || runtime.credentials.is_some() {
                runtime.pending = None;
                runtime.account = Some(account.clone());
                runtime.credentials = Some(credentials);
                runtime.reauth_required = false;
                runtime.reauth_reason = None;
                runtime.last_error = None;
                true
            } else {
                false
            }
        };
        if !committed {
            let store = Arc::clone(&self.inner.store);
            let account_id = account.account_id;
            let _ = tokio::task::spawn_blocking(move || store.delete(account_id)).await;
            return Err(AuthError::Cancelled);
        }
        Ok(account)
    }

    async fn verify_user(
        &self,
        access_token: &str,
        cancel: &CancellationToken,
    ) -> Result<GitHubUser, AuthError> {
        let token_provider =
            Arc::new(StaticTokenProvider::bearer(access_token).with_namespace("auth-verify"));
        let dependencies =
            ClientDependencies::new(Arc::clone(&self.inner.api_transport), token_provider)
                .with_time_source(Arc::clone(&self.inner.time))
                .with_jitter(Arc::clone(&self.inner.jitter));
        let client = GitHubClient::from_parts(self.inner.config.api.clone(), dependencies);
        let outcome = client
            .get_authenticated_user_cancellable(Some(cancel))
            .await
            .map_err(|error| match error {
                GitHubError::Cancelled => AuthError::Cancelled,
                other => AuthError::UserVerificationFailed {
                    kind: other.kind(),
                    message: sanitize_text(&other.to_string(), Some(access_token)),
                },
            })?;
        match outcome {
            FetchOutcome::Modified { data, .. } => {
                if data.id == 0
                    || data.login.trim().is_empty()
                    || data.login.chars().any(char::is_control)
                {
                    Err(AuthError::InvalidResponse(
                        "authenticated user response was incomplete".to_string(),
                    ))
                } else {
                    Ok(data)
                }
            }
            FetchOutcome::NotModified { .. } => Err(AuthError::InvalidResponse(
                "user verification unexpectedly returned 304".to_string(),
            )),
        }
    }

    async fn refresh_once(&self, force: bool) -> Result<(), AuthError> {
        let _gate = self.inner.refresh_gate.lock().await;
        let now = unix_now(self.inner.time.as_ref());
        let snapshot = {
            let mut runtime = self.runtime();
            if runtime.reauth_required {
                return Err(AuthError::ReauthRequired {
                    reason: runtime.reauth_reason.unwrap_or(ReauthReason::Unauthorized),
                });
            }
            let Some(account) = runtime.account.clone() else {
                return Err(AuthError::NotAuthenticated);
            };
            let Some(credentials) = runtime.credentials.as_ref() else {
                return Err(AuthError::NotAuthenticated);
            };
            let access_expiring = credentials.expires_at().is_some_and(|expires_at| {
                now.saturating_add(self.inner.config.refresh_skew.as_secs()) >= expires_at
            });
            if !force && !access_expiring {
                return Ok(());
            }
            let Some(refresh_token) = credentials.refresh_token() else {
                let error = AuthError::ReauthRequired {
                    reason: ReauthReason::RefreshTokenMissing,
                };
                runtime.reauth_required = true;
                runtime.reauth_reason = Some(ReauthReason::RefreshTokenMissing);
                runtime.last_error = Some(error.kind());
                return Err(error);
            };
            if credentials
                .refresh_expires_at()
                .is_some_and(|expires_at| now >= expires_at)
            {
                let error = AuthError::ReauthRequired {
                    reason: ReauthReason::RefreshTokenExpired,
                };
                runtime.reauth_required = true;
                runtime.reauth_reason = Some(ReauthReason::RefreshTokenExpired);
                runtime.last_error = Some(error.kind());
                return Err(error);
            }
            let refresh_token = Zeroizing::new(refresh_token.to_string());
            let cancel = CancellationToken::new();
            runtime.refresh_cancel = Some(cancel.clone());
            (account, refresh_token, cancel)
        };

        let result = self.perform_refresh(&snapshot.1, &snapshot.2).await;
        {
            let mut runtime = self.runtime();
            runtime.refresh_cancel = None;
        }

        match result {
            Ok(grant) => self.commit_refresh(&snapshot.0, grant, &snapshot.2).await,
            Err(error) => {
                let mut runtime = self.runtime();
                if !matches!(error, AuthError::Cancelled) {
                    runtime.last_error = Some(error.kind());
                }
                if let AuthError::ReauthRequired { reason } = &error {
                    runtime.reauth_required = true;
                    runtime.reauth_reason = Some(*reason);
                }
                Err(error)
            }
        }
    }

    async fn perform_refresh(
        &self,
        refresh_token: &str,
        cancel: &CancellationToken,
    ) -> Result<TokenGrant, AuthError> {
        let client_id = self.inner.config.client_id.clone();
        let mut attempts = 0u32;
        loop {
            if cancel.is_cancelled() {
                return Err(AuthError::Cancelled);
            }
            let future = self
                .inner
                .oauth
                .refresh_access_token(&client_id, refresh_token);
            let response = match await_cancellable(future, cancel).await {
                Ok(result) => result,
                Err(AuthError::Cancelled) => return Err(AuthError::Cancelled),
                Err(error) => return Err(error),
            };

            let response = match response {
                Ok(response) => response,
                Err(error) => {
                    if matches!(error, TransportError::Cancelled) || cancel.is_cancelled() {
                        return Err(AuthError::Cancelled);
                    }
                    attempts = attempts.saturating_add(1);
                    if attempts > self.inner.config.api.retry.max_retries {
                        return Err(map_transport_error(
                            "refresh endpoint",
                            &error,
                            attempts,
                            Some(refresh_token),
                        ));
                    }
                    let delay = self
                        .inner
                        .config
                        .api
                        .retry
                        .exponential_delay(attempts - 1, self.inner.jitter.as_ref());
                    sleep_or_cancel(self.inner.time.as_ref(), cancel, delay).await?;
                    continue;
                }
            };

            let status = response.status();
            if (500..=599).contains(&status) || status == 429 {
                attempts = attempts.saturating_add(1);
                if attempts > self.inner.config.api.retry.max_retries {
                    return Err(AuthError::Server {
                        status,
                        message: format!("refresh endpoint returned HTTP {status}"),
                        attempts,
                    });
                }
                let delay = self
                    .inner
                    .config
                    .api
                    .retry
                    .exponential_delay(attempts - 1, self.inner.jitter.as_ref());
                sleep_or_cancel(self.inner.time.as_ref(), cancel, delay).await?;
                continue;
            }

            match parse_token_response(response, Some(refresh_token))? {
                TokenResponseOutcome::Success(grant) => return Ok(grant),
                TokenResponseOutcome::OAuthError(payload) => {
                    return Err(refresh_oauth_error(payload));
                }
                TokenResponseOutcome::EndpointNotFound => return Err(AuthError::EndpointNotFound),
                TokenResponseOutcome::HttpRejected { status } => {
                    return Err(match status {
                        400 | 401 => AuthError::ReauthRequired {
                            reason: ReauthReason::Unauthorized,
                        },
                        _ => AuthError::InvalidResponse(format!(
                            "refresh endpoint returned HTTP {status}"
                        )),
                    });
                }
            }
        }
    }

    async fn commit_refresh(
        &self,
        account: &AuthAccount,
        grant: TokenGrant,
        cancel: &CancellationToken,
    ) -> Result<(), AuthError> {
        if cancel.is_cancelled() {
            return Err(AuthError::Cancelled);
        }
        let now = unix_now(self.inner.time.as_ref());
        let expires_at = grant.expires_in.map(|secs| now.saturating_add(secs));
        let refresh_expires_at = grant.refresh_token.as_ref().and_then(|_| {
            grant
                .refresh_token_expires_in
                .map(|secs| now.saturating_add(secs))
        });
        let credentials = GitHubCredentials::new(
            account.account_id,
            grant.access_token.as_str().to_owned(),
            grant
                .refresh_token
                .as_ref()
                .map(|token| token.as_str().to_owned()),
            expires_at,
            refresh_expires_at,
        )
        .map_err(|_| {
            AuthError::InvalidResponse("refreshed GitHub credentials failed validation".to_string())
        })?;
        drop(grant);

        if cancel.is_cancelled() {
            return Err(AuthError::Cancelled);
        }
        let credentials = store_credentials(Arc::clone(&self.inner.store), credentials).await?;

        let disconnected = {
            let mut runtime = self.runtime();
            if runtime.credentials.is_none() && !runtime.reauth_required {
                true
            } else {
                let login = runtime
                    .account
                    .as_ref()
                    .and_then(|current| current.login.clone())
                    .or_else(|| account.login.clone());
                runtime.credentials = Some(credentials);
                runtime.account = Some(AuthAccount {
                    account_id: account.account_id,
                    login,
                });
                runtime.reauth_required = false;
                runtime.reauth_reason = None;
                runtime.last_error = None;
                false
            }
        };
        if disconnected {
            let store = Arc::clone(&self.inner.store);
            let account_id = account.account_id;
            let _ = tokio::task::spawn_blocking(move || store.delete(account_id)).await;
            return Err(AuthError::Cancelled);
        }
        Ok(())
    }
}

/// `TokenProvider` backed by [`AuthService`]'s active credentials.
///
/// Tokens are read from memory loaded from the OS secret store; they never
/// appear in `Debug`/status/DTOs. After refresh the provider returns the new
/// token; after Disconnect/ReauthRequired it returns `None`.
pub struct AuthTokenProvider {
    inner: Arc<AuthInner>,
    namespace: String,
}

impl TokenProvider for AuthTokenProvider {
    fn token(&self) -> Option<SecretString> {
        let runtime = self
            .inner
            .runtime
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if runtime.reauth_required {
            return None;
        }
        let credentials = runtime.credentials.as_ref()?;
        let token = credentials.access_token();
        if token.is_empty() {
            None
        } else {
            Some(SecretString::new(token.to_string()))
        }
    }

    fn cache_namespace(&self) -> &str {
        &self.namespace
    }
}

impl fmt::Debug for AuthTokenProvider {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AuthTokenProvider")
            .field("namespace", &self.namespace)
            .finish_non_exhaustive()
    }
}

fn self_flow_active(inner: &AuthInner, flow_id: u64) -> bool {
    inner
        .runtime
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .pending
        .as_ref()
        .is_some_and(|pending| pending.flow_id == flow_id && !pending.cancel.is_cancelled())
}

async fn store_credentials(
    store: Arc<dyn SecretStore>,
    credentials: GitHubCredentials,
) -> Result<GitHubCredentials, AuthError> {
    tokio::task::spawn_blocking(move || {
        store.store(&credentials)?;
        Ok(credentials)
    })
    .await
    .map_err(|_| AuthError::Internal("credential storage task failed"))?
    .map_err(AuthError::SecretStore)
}

async fn await_cancellable<F>(
    future: F,
    cancel: &CancellationToken,
) -> Result<Result<OAuthResponse, TransportError>, AuthError>
where
    F: Future<Output = Result<OAuthResponse, TransportError>>,
{
    tokio::select! {
        _ = cancel.cancelled() => Err(AuthError::Cancelled),
        result = future => Ok(result),
    }
}

async fn sleep_or_cancel(
    time: &dyn TimeSource,
    cancel: &CancellationToken,
    duration: Duration,
) -> Result<(), AuthError> {
    if cancel.is_cancelled() {
        return Err(AuthError::Cancelled);
    }
    if duration.is_zero() {
        return Ok(());
    }
    tokio::select! {
        _ = cancel.cancelled() => Err(AuthError::Cancelled),
        _ = time.sleep(duration) => Ok(()),
    }
}

fn unix_now(time: &dyn TimeSource) -> u64 {
    time.now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn map_transport_error(
    operation: &str,
    error: &TransportError,
    attempts: u32,
    known_secret: Option<&str>,
) -> AuthError {
    match error {
        TransportError::Cancelled => AuthError::Cancelled,
        TransportError::Timeout => AuthError::Timeout {
            message: format!("{operation} timed out"),
            attempts,
        },
        TransportError::Network { message } | TransportError::Other { message } => {
            let sanitized = sanitize_text(message, known_secret);
            let message = if sanitized.is_empty() {
                format!("{operation} transport failure")
            } else {
                format!("{operation}: {sanitized}")
            };
            AuthError::Network { message, attempts }
        }
    }
}

fn oauth_error_to_auth_error(payload: OAuthErrorPayload) -> AuthError {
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

fn refresh_oauth_error(payload: OAuthErrorPayload) -> AuthError {
    match payload.code.as_str() {
        "bad_refresh_token" => AuthError::ReauthRequired {
            reason: ReauthReason::BadRefreshToken,
        },
        "expired_token" => AuthError::ReauthRequired {
            reason: ReauthReason::RefreshTokenExpired,
        },
        "access_denied" => AuthError::ReauthRequired {
            reason: ReauthReason::Revoked,
        },
        "incorrect_client_credentials" => AuthError::InvalidClientCredentials,
        "unsupported_grant_type" => AuthError::UnsupportedGrantType,
        _ => AuthError::OAuthError {
            code: payload.code,
            description: payload.description,
        },
    }
}

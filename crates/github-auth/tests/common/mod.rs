#![allow(dead_code)]

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use github_api_client::{
    ClientConfig, FakeTime, FixedJitter, HttpRequest, MockTransport, RetryPolicy, TimeSource,
};
use github_auth::{
    AuthConfig, AuthService, GitHubOAuthTransport, OAuthTransport, OFFICIAL_VERIFICATION_URI,
};
use secure_credentials::{
    GitHubCredentials, GitHubSecretStore, SecretBackend, SecretStore, SecretStoreError,
};
use serde_json::json;

pub const ACCESS_TOKEN: &str = "ghu_synthetic01";
pub const REFRESH_TOKEN: &str = "ghr_synthetic01";
pub const NEW_ACCESS_TOKEN: &str = "ghu_synthetic02";
pub const NEW_REFRESH_TOKEN: &str = "ghr_synthetic02";
pub const DEVICE_CODE: &str = "device-code-synthetic-01";
pub const USER_CODE: &str = "WDJB-MJHT";
pub const CLIENT_ID: &str = "Iv1.test-client-id";
pub const ACCOUNT_ID: u64 = 123456;
pub const ACCOUNT_LOGIN: &str = "octocat";
pub const START_EPOCH: u64 = 1_800_000_000;

#[derive(Debug, Default)]
struct BackendState {
    records: BTreeMap<String, Vec<u8>>,
    fail_store: Option<SecretStoreError>,
    fail_load: Option<SecretStoreError>,
    fail_delete: Option<SecretStoreError>,
    store_calls: u32,
    load_calls: u32,
    delete_calls: u32,
}

#[derive(Clone, Debug, Default)]
pub struct MockSecretBackend {
    state: Arc<Mutex<BackendState>>,
}

impl MockSecretBackend {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn fail_store(&self, error: SecretStoreError) {
        self.state.lock().unwrap().fail_store = Some(error);
    }

    pub fn clear_fail_store(&self) {
        self.state.lock().unwrap().fail_store = None;
    }

    pub fn fail_load(&self, error: SecretStoreError) {
        self.state.lock().unwrap().fail_load = Some(error);
    }

    pub fn fail_delete(&self, error: SecretStoreError) {
        self.state.lock().unwrap().fail_delete = Some(error);
    }

    pub fn clear_fail_delete(&self) {
        self.state.lock().unwrap().fail_delete = None;
    }

    pub fn raw_record(&self, account: &str) -> Option<Vec<u8>> {
        self.state.lock().unwrap().records.get(account).cloned()
    }

    pub fn record_count(&self) -> usize {
        self.state.lock().unwrap().records.len()
    }

    pub fn store_calls(&self) -> u32 {
        self.state.lock().unwrap().store_calls
    }

    pub fn load_calls(&self) -> u32 {
        self.state.lock().unwrap().load_calls
    }

    pub fn delete_calls(&self) -> u32 {
        self.state.lock().unwrap().delete_calls
    }
}

impl SecretBackend for MockSecretBackend {
    fn store_raw(&self, account: &str, payload: &[u8]) -> Result<(), SecretStoreError> {
        let mut state = self.state.lock().unwrap();
        state.store_calls += 1;
        if let Some(error) = state.fail_store.clone() {
            return Err(error);
        }
        state.records.insert(account.to_string(), payload.to_vec());
        Ok(())
    }

    fn load_raw(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let mut state = self.state.lock().unwrap();
        state.load_calls += 1;
        if let Some(error) = state.fail_load.clone() {
            return Err(error);
        }
        Ok(state.records.get(account).cloned())
    }

    fn delete_raw(&self, account: &str) -> Result<(), SecretStoreError> {
        let mut state = self.state.lock().unwrap();
        state.delete_calls += 1;
        if let Some(error) = state.fail_delete.clone() {
            return Err(error);
        }
        state.records.remove(account);
        Ok(())
    }
}

pub fn default_config() -> AuthConfig {
    let retry = RetryPolicy {
        max_retries: 2,
        base_delay: Duration::from_secs(1),
        max_delay: Duration::from_secs(4),
        jitter: false,
        ..RetryPolicy::default()
    };
    let api = ClientConfig::new()
        .with_api_base_url_str("https://api.github.com")
        .expect("valid API URL")
        .with_user_agent("github-desktop-widget-auth-test/0.1")
        .with_retry_policy(retry);
    AuthConfig::new(CLIENT_ID).with_api_config(api)
}

pub struct Harness {
    pub service: AuthService,
    pub transport: Arc<MockTransport>,
    pub backend: MockSecretBackend,
    pub store: Arc<GitHubSecretStore<MockSecretBackend>>,
    pub time: Arc<FakeTime>,
    pub config: AuthConfig,
}

impl Harness {
    pub fn new() -> Self {
        Self::with_config(default_config())
    }

    pub fn with_config(config: AuthConfig) -> Self {
        let transport = Arc::new(MockTransport::new());
        let backend = MockSecretBackend::new();
        let store = Arc::new(GitHubSecretStore::new(backend.clone()));
        let time = Arc::new(FakeTime::epoch(START_EPOCH));
        let service = build_service(
            config.clone(),
            Arc::clone(&transport),
            Arc::clone(&store) as Arc<dyn SecretStore>,
            Arc::clone(&time),
            Arc::new(FixedJitter(0.0)),
        );
        Self {
            service,
            transport,
            backend,
            store,
            time,
            config,
        }
    }

    /// Build a second service over the same durable backend/time/transport
    /// (simulates an application restart).
    pub fn restarted(&self) -> AuthService {
        build_service(
            self.config.clone(),
            Arc::clone(&self.transport),
            Arc::clone(&self.store) as Arc<dyn SecretStore>,
            Arc::clone(&self.time),
            Arc::new(FixedJitter(0.0)),
        )
    }

    pub async fn connect_via_device_flow(&self) -> github_auth::AuthAccount {
        push_device_code(&self.transport, 900, 5);
        let prompt = self.service.start_device_flow().await.expect("start flow");
        assert_eq!(prompt.user_code, USER_CODE);
        assert_eq!(prompt.verification_uri, OFFICIAL_VERIFICATION_URI);
        push_token_success(
            &self.transport,
            ACCESS_TOKEN,
            Some(REFRESH_TOKEN),
            Some(28_800),
            Some(15_897_600),
        );
        push_user_ok(&self.transport, ACCOUNT_ID, ACCOUNT_LOGIN);
        self.service.poll().await.expect("device flow succeeds")
    }

    pub async fn restore_with_credentials(
        &self,
        account_id: u64,
        login: Option<&str>,
        access_token: &str,
        refresh_token: Option<&str>,
        expires_at: Option<u64>,
        refresh_expires_at: Option<u64>,
    ) {
        let credentials = GitHubCredentials::new(
            account_id,
            access_token,
            refresh_token.map(ToString::to_string),
            expires_at,
            refresh_expires_at,
        )
        .expect("valid synthetic credentials");
        self.store.store(&credentials).expect("store credentials");
        assert!(self
            .service
            .restore_account(account_id, login.map(ToString::to_string))
            .await
            .expect("restore account"));
    }
}

pub fn build_service(
    config: AuthConfig,
    transport: Arc<MockTransport>,
    store: Arc<dyn SecretStore>,
    time: Arc<FakeTime>,
    jitter: Arc<dyn github_api_client::JitterSource>,
) -> AuthService {
    let oauth: Arc<dyn OAuthTransport> = Arc::new(
        GitHubOAuthTransport::new(
            &config.oauth_base_url,
            &config.api.user_agent,
            config.api.rest_timeout,
            transport.clone(),
        )
        .expect("valid OAuth transport"),
    );
    let dependencies = github_auth::AuthDependencies::new(oauth, store, transport)
        .with_time_source(time as Arc<dyn TimeSource>)
        .with_jitter(jitter);
    AuthService::from_parts(config, dependencies).expect("valid auth service")
}

pub fn push_device_code(transport: &MockTransport, expires_in: u64, interval: u64) {
    transport.push_json(
        200,
        &[],
        &json!({
            "device_code": DEVICE_CODE,
            "user_code": USER_CODE,
            "verification_uri": OFFICIAL_VERIFICATION_URI,
            "expires_in": expires_in,
            "interval": interval
        }),
    );
}

pub fn push_token_success(
    transport: &MockTransport,
    access_token: &str,
    refresh_token: Option<&str>,
    expires_in: Option<u64>,
    refresh_token_expires_in: Option<u64>,
) {
    let mut body = serde_json::Map::new();
    body.insert("access_token".to_string(), json!(access_token));
    body.insert("token_type".to_string(), json!("bearer"));
    body.insert("scope".to_string(), json!(""));
    if let Some(expires_in) = expires_in {
        body.insert("expires_in".to_string(), json!(expires_in));
    }
    if let Some(refresh_token) = refresh_token {
        body.insert("refresh_token".to_string(), json!(refresh_token));
    }
    if let Some(refresh_token_expires_in) = refresh_token_expires_in {
        body.insert(
            "refresh_token_expires_in".to_string(),
            json!(refresh_token_expires_in),
        );
    }
    transport.push_json(200, &[], &serde_json::Value::Object(body));
}

pub fn push_oauth_error(
    transport: &MockTransport,
    code: &str,
    description: Option<&str>,
    interval: Option<u64>,
) {
    let mut body = serde_json::Map::new();
    body.insert("error".to_string(), json!(code));
    if let Some(description) = description {
        body.insert("error_description".to_string(), json!(description));
    }
    if let Some(interval) = interval {
        body.insert("interval".to_string(), json!(interval));
    }
    transport.push_json(200, &[], &serde_json::Value::Object(body));
}

pub fn push_user_ok(transport: &MockTransport, id: u64, login: &str) {
    transport.push_json(
        200,
        &[],
        &json!({
            "id": id,
            "login": login,
            "type": "User"
        }),
    );
}

pub fn push_status(transport: &MockTransport, status: u16, body: &str) {
    transport.push_response(status, &[], body);
}

pub fn body_string(request: &HttpRequest) -> String {
    String::from_utf8_lossy(request.body.as_deref().unwrap_or_default()).into_owned()
}

pub fn form_pairs(request: &HttpRequest) -> Vec<(String, String)> {
    let body = body_string(request);
    url::form_urlencoded::parse(body.as_bytes())
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect()
}

pub fn form_value(request: &HttpRequest, key: &str) -> Option<String> {
    form_pairs(request)
        .into_iter()
        .find(|(candidate, _)| candidate == key)
        .map(|(_, value)| value)
}

pub fn header<'a>(request: &'a HttpRequest, name: &str) -> Option<&'a str> {
    request
        .headers
        .get(name)
        .and_then(|value| value.to_str().ok())
}

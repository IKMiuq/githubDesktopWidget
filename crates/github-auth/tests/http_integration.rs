mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    MockSecretBackend, ACCESS_TOKEN, ACCOUNT_ID, ACCOUNT_LOGIN, CLIENT_ID, DEVICE_CODE,
    NEW_ACCESS_TOKEN, NEW_REFRESH_TOKEN, REFRESH_TOKEN, USER_CODE,
};
use github_api_client::RetryPolicy;
use github_auth::{AuthConfig, AuthError, AuthService, AuthState, OFFICIAL_VERIFICATION_URI};
use secure_credentials::{GitHubCredentials, GitHubSecretStore, SecretStore};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn integration_config(server: &MockServer) -> AuthConfig {
    let retry = RetryPolicy {
        max_retries: 0,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
        jitter: false,
        ..RetryPolicy::default()
    };
    AuthConfig::new(CLIENT_ID)
        .with_oauth_base_url_str(&server.uri())
        .expect("oauth URL")
        .with_api_base_url_str(&server.uri())
        .expect("api URL")
        .with_api_config(
            github_api_client::ClientConfig::new()
                .with_api_base_url_str(&server.uri())
                .expect("api URL")
                .with_user_agent("github-desktop-widget-auth-integration/0.1")
                .with_retry_policy(retry),
        )
}

fn store_with_backend() -> (Arc<GitHubSecretStore<MockSecretBackend>>, MockSecretBackend) {
    let backend = MockSecretBackend::new();
    let store = Arc::new(GitHubSecretStore::new(backend.clone()));
    (store, backend)
}

#[tokio::test]
async fn device_flow_and_user_verification_work_over_real_http() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login/device/code"))
        .and(header("accept", "application/json"))
        .and(header("content-type", "application/x-www-form-urlencoded"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": DEVICE_CODE,
            "user_code": USER_CODE,
            "verification_uri": "https://evil.example/device",
            "expires_in": 900,
            "interval": 5
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .and(header("accept", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": ACCESS_TOKEN,
            "token_type": "bearer",
            "scope": "",
            "expires_in": 28800,
            "refresh_token": REFRESH_TOKEN,
            "refresh_token_expires_in": 15897600
        })))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", format!("Bearer {ACCESS_TOKEN}")))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", "2026-03-10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": ACCOUNT_ID,
            "login": ACCOUNT_LOGIN,
            "type": "User"
        })))
        .mount(&server)
        .await;

    let (store, _backend) = store_with_backend();
    let service = AuthService::with_reqwest(
        integration_config(&server),
        Arc::clone(&store) as Arc<dyn SecretStore>,
    )
    .expect("service");

    let prompt = service.start_device_flow().await.expect("start");
    assert_eq!(prompt.user_code, USER_CODE);
    assert_eq!(prompt.verification_uri, OFFICIAL_VERIFICATION_URI);
    let account = service.poll().await.expect("poll succeeds");
    assert_eq!(account.account_id, ACCOUNT_ID);
    assert_eq!(account.login.as_deref(), Some(ACCOUNT_LOGIN));
    assert!(matches!(
        service.status().state,
        AuthState::Connected { .. }
    ));

    let stored = store
        .load(ACCOUNT_ID)
        .expect("load")
        .expect("credentials stored");
    assert_eq!(stored.access_token(), ACCESS_TOKEN);
    assert_eq!(stored.refresh_token(), Some(REFRESH_TOKEN));
    assert!(stored.expires_at().is_some());
    assert!(stored.refresh_expires_at().is_some());

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 3);
    let device_request = &requests[0];
    assert_eq!(device_request.url.path(), "/login/device/code");
    let device_body = std::str::from_utf8(&device_request.body).unwrap();
    assert!(device_body.contains(&format!("client_id={CLIENT_ID}")));
    assert!(!device_body.contains("client_secret"));
    assert!(device_request.headers.get("authorization").is_none());

    let token_request = &requests[1];
    assert_eq!(token_request.url.path(), "/login/oauth/access_token");
    let token_pairs = url::form_urlencoded::parse(&token_request.body)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    assert!(token_pairs
        .iter()
        .any(|(key, value)| key == "device_code" && value == DEVICE_CODE));
    assert!(token_pairs.iter().any(|(key, value)| key == "grant_type"
        && value == "urn:ietf:params:oauth:grant-type:device_code"));
    assert!(token_pairs.iter().all(|(key, _)| key != "client_secret"));
    assert!(token_request.headers.get("authorization").is_none());

    let user_request = &requests[2];
    assert_eq!(user_request.url.path(), "/user");
    assert_eq!(
        user_request
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("Bearer {ACCESS_TOKEN}")
    );
}

#[tokio::test]
async fn access_denied_over_real_http_stops_polling_without_retry() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login/device/code"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "device_code": DEVICE_CODE,
            "user_code": USER_CODE,
            "verification_uri": OFFICIAL_VERIFICATION_URI,
            "expires_in": 900,
            "interval": 5
        })))
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "error": "access_denied",
            "error_description": "The user denied access"
        })))
        .mount(&server)
        .await;

    let (store, _backend) = store_with_backend();
    let service = AuthService::with_reqwest(
        integration_config(&server),
        Arc::clone(&store) as Arc<dyn SecretStore>,
    )
    .expect("service");
    service.start_device_flow().await.expect("start");
    let error = service.poll().await.expect_err("denied");
    assert_eq!(error, AuthError::AccessDenied);
    assert!(matches!(service.status().state, AuthState::Disconnected));
    assert!(store.load(ACCOUNT_ID).expect("load").is_none());

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].url.path(), "/login/oauth/access_token");
}

#[tokio::test]
async fn refresh_over_real_http_sends_no_client_secret_and_replaces_credentials() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/login/oauth/access_token"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "access_token": NEW_ACCESS_TOKEN,
            "token_type": "bearer",
            "scope": "",
            "expires_in": 28800,
            "refresh_token": NEW_REFRESH_TOKEN,
            "refresh_token_expires_in": 15897600
        })))
        .mount(&server)
        .await;

    let (store, backend) = store_with_backend();
    let old = GitHubCredentials::new(
        ACCOUNT_ID,
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN.to_string()),
        Some(1),
        Some(u64::MAX - 1),
    )
    .expect("old credentials");
    store.store(&old).expect("store old");
    let service = AuthService::with_reqwest(
        integration_config(&server),
        Arc::clone(&store) as Arc<dyn SecretStore>,
    )
    .expect("service");
    assert!(service
        .restore_account(ACCOUNT_ID, Some(ACCOUNT_LOGIN.to_string()))
        .await
        .expect("restore"));
    service.ensure_fresh_token().await.expect("refresh");
    let stored = store
        .load(ACCOUNT_ID)
        .expect("load")
        .expect("refreshed credentials");
    assert_eq!(stored.access_token(), NEW_ACCESS_TOKEN);
    assert_eq!(stored.refresh_token(), Some(NEW_REFRESH_TOKEN));
    assert_eq!(backend.record_count(), 1);

    let requests = server.received_requests().await.expect("requests");
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.url.path(), "/login/oauth/access_token");
    let pairs = url::form_urlencoded::parse(&request.body)
        .map(|(key, value)| (key.into_owned(), value.into_owned()))
        .collect::<Vec<_>>();
    assert!(pairs
        .iter()
        .any(|(key, value)| key == "grant_type" && value == "refresh_token"));
    assert!(pairs
        .iter()
        .any(|(key, value)| key == "refresh_token" && value == REFRESH_TOKEN));
    assert!(pairs.iter().all(|(key, _)| key != "client_secret"));
    assert!(request.headers.get("authorization").is_none());
}

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    body_string, form_pairs, form_value, header, push_device_code, push_oauth_error, push_status,
    push_token_success, push_user_ok, Harness, ACCESS_TOKEN, ACCOUNT_ID, ACCOUNT_LOGIN, CLIENT_ID,
    DEVICE_CODE, REFRESH_TOKEN, START_EPOCH, USER_CODE,
};
use github_api_client::{FixedJitter, RetryPolicy, TokenProvider, TransportError};
use github_auth::{
    AuthError, AuthErrorKind, AuthState, GitHubOAuthTransport, OAuthResponse, OAuthTransport,
    OFFICIAL_VERIFICATION_URI,
};
use secure_credentials::{SecretStore, SecretStoreError};
use serde_json::json;

#[tokio::test]
async fn start_device_flow_returns_official_prompt_and_never_exposes_device_code() {
    let h = Harness::new();
    h.transport.push_json(
        200,
        &[],
        &json!({
            "device_code": DEVICE_CODE,
            "user_code": USER_CODE,
            "verification_uri": "https://evil.example/device",
            "expires_in": 900,
            "interval": 5
        }),
    );

    let prompt = h.service.start_device_flow().await.expect("start flow");
    assert_eq!(prompt.user_code, USER_CODE);
    assert_eq!(prompt.verification_uri, OFFICIAL_VERIFICATION_URI);
    assert_eq!(prompt.verification_uri, "https://github.com/login/device");
    assert_eq!(prompt.expires_in, 900);
    assert_eq!(prompt.interval_secs, 5);

    let status = h.service.status();
    assert!(matches!(status.state, AuthState::Authorizing { .. }));
    assert_eq!(status.last_error, None);
    let status_json = serde_json::to_string(&status).unwrap();
    assert!(!status_json.contains(DEVICE_CODE));
    assert!(!status_json.contains(ACCESS_TOKEN));
    assert!(!format!("{:?}", h.service).contains(DEVICE_CODE));
    assert!(!format!("{prompt:?}").contains(DEVICE_CODE));

    let requests = h.transport.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method.as_str(), "POST");
    assert_eq!(request.url.as_str(), "https://github.com/login/device/code");
    assert_eq!(header(request, "accept"), Some("application/json"));
    assert_eq!(
        header(request, "content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert!(header(request, "user-agent").is_some_and(|value| !value.is_empty()));
    assert!(header(request, "authorization").is_none());
    let form = form_pairs(request);
    assert_eq!(form_value(request, "client_id").as_deref(), Some(CLIENT_ID));
    assert_eq!(form_value(request, "scope"), None);
    assert!(form.iter().all(|(key, _)| key != "client_secret"));
    assert!(!body_string(request).contains("client_secret"));
    assert!(!format!("{request:?}").contains(DEVICE_CODE));
}

#[tokio::test]
async fn start_device_flow_can_request_offline_access_without_adding_permissions() {
    let mut config = common::default_config();
    config.request_offline_access = true;
    let h = Harness::with_config(config);
    push_device_code(&h.transport, 900, 5);

    h.service.start_device_flow().await.expect("start flow");
    let requests = h.transport.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        form_value(&requests[0], "scope").as_deref(),
        Some("offline_access")
    );
    assert!(!body_string(&requests[0]).contains("client_secret"));
}

#[tokio::test]
async fn start_device_flow_maps_http_and_transport_errors_without_retry() {
    let h = Harness::new();
    push_status(&h.transport, 404, "Not Found");
    let error = h.service.start_device_flow().await.expect_err("404");
    assert_eq!(error, AuthError::EndpointNotFound);
    assert_eq!(error.code(), "auth_endpoint_not_found");
    assert_eq!(h.transport.request_count(), 1);
    assert_eq!(
        h.service.status().last_error,
        Some(AuthErrorKind::EndpointNotFound)
    );
    assert_eq!(h.service.poll().await, Err(AuthError::NoActiveFlow));

    let h = Harness::new();
    push_status(&h.transport, 503, "Service Unavailable");
    let error = h.service.start_device_flow().await.expect_err("503");
    assert!(matches!(
        error,
        AuthError::Server {
            status: 503,
            attempts: 1,
            ..
        }
    ));
    assert_eq!(h.transport.request_count(), 1);

    let h = Harness::new();
    h.transport.push_error(TransportError::Timeout);
    let error = h.service.start_device_flow().await.expect_err("timeout");
    assert!(matches!(error, AuthError::Timeout { attempts: 1, .. }));
    assert_eq!(h.transport.request_count(), 1);

    let h = Harness::new();
    h.transport.push_error(TransportError::Network {
        message: format!("failed {ACCESS_TOKEN} Bearer secret-value"),
    });
    let error = h.service.start_device_flow().await.expect_err("network");
    match &error {
        AuthError::Network { message, attempts } => {
            assert_eq!(*attempts, 1);
            assert!(!message.contains(ACCESS_TOKEN));
            assert!(!message.contains("secret-value"));
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let formatted = format!("{error} {error:?}");
    assert!(!formatted.contains(ACCESS_TOKEN));
    assert!(!formatted.contains("secret-value"));
}

#[tokio::test]
async fn start_device_flow_rejects_missing_server_fields() {
    let h = Harness::new();
    h.transport.push_json(
        200,
        &[],
        &json!({
            "device_code": DEVICE_CODE,
            "verification_uri": OFFICIAL_VERIFICATION_URI
        }),
    );
    let error = h
        .service
        .start_device_flow()
        .await
        .expect_err("no user code");
    assert!(matches!(error, AuthError::InvalidResponse(_)));
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
}

#[tokio::test]
async fn full_device_flow_pending_slow_down_success_verifies_user_and_stores_credentials() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    let prompt = h.service.start_device_flow().await.expect("start flow");
    assert_eq!(prompt.interval_secs, 5);

    push_oauth_error(&h.transport, "authorization_pending", None, None);
    push_oauth_error(&h.transport, "slow_down", None, None);
    push_oauth_error(&h.transport, "authorization_pending", None, None);
    push_token_success(
        &h.transport,
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );
    push_user_ok(&h.transport, ACCOUNT_ID, ACCOUNT_LOGIN);

    let account = h.service.poll().await.expect("flow succeeds");
    assert_eq!(account.account_id, ACCOUNT_ID);
    assert_eq!(account.login.as_deref(), Some(ACCOUNT_LOGIN));

    // pending (5s) -> slow_down (+5s => 10s) -> pending (10s) => current time +25s.
    assert_eq!(
        h.time.sleeps(),
        vec![
            Duration::from_secs(5),
            Duration::from_secs(10),
            Duration::from_secs(10)
        ]
    );
    let issued_at = START_EPOCH + 25;
    let credentials = h
        .store
        .load(ACCOUNT_ID)
        .expect("load credentials")
        .expect("stored credentials");
    assert_eq!(credentials.access_token(), ACCESS_TOKEN);
    assert_eq!(credentials.refresh_token(), Some(REFRESH_TOKEN));
    assert_eq!(credentials.expires_at(), Some(issued_at + 28_800));
    assert_eq!(
        credentials.refresh_expires_at(),
        Some(issued_at + 15_897_600)
    );
    assert_eq!(h.backend.store_calls(), 1);
    assert_eq!(h.backend.record_count(), 1);

    let status = h.service.status();
    assert!(matches!(status.state, AuthState::Connected { .. }));
    assert_eq!(
        status.account().map(|account| account.account_id),
        Some(ACCOUNT_ID)
    );
    assert_eq!(
        status
            .account()
            .and_then(|account| account.login.as_deref()),
        Some(ACCOUNT_LOGIN)
    );
    let status_json = serde_json::to_string(&status).unwrap();
    assert!(!status_json.contains(ACCESS_TOKEN));
    assert!(!status_json.contains(REFRESH_TOKEN));
    assert!(!status_json.contains(DEVICE_CODE));

    let provider = h.service.token_provider().expect("token provider");
    assert_eq!(provider.cache_namespace(), format!("account-{ACCOUNT_ID}"));
    let token = provider.token().expect("token present");
    assert!(!token.is_empty());
    assert_eq!(format!("{token:?}"), "SecretString([REDACTED])");
    assert!(!format!("{provider:?}").contains(ACCESS_TOKEN));
    assert!(!format!("{credentials:?}").contains(ACCESS_TOKEN));
    assert!(!format!("{credentials:?}").contains(REFRESH_TOKEN));

    let requests = h.transport.requests();
    assert_eq!(requests.len(), 6);
    assert_eq!(requests[0].url.path(), "/login/device/code");
    for request in &requests[1..5] {
        assert_eq!(request.method.as_str(), "POST");
        assert_eq!(request.url.path(), "/login/oauth/access_token");
        assert_eq!(header(request, "accept"), Some("application/json"));
        assert_eq!(
            header(request, "content-type"),
            Some("application/x-www-form-urlencoded")
        );
        assert!(header(request, "authorization").is_none());
        assert_eq!(form_value(request, "client_id").as_deref(), Some(CLIENT_ID));
        assert_eq!(
            form_value(request, "device_code").as_deref(),
            Some(DEVICE_CODE)
        );
        assert_eq!(
            form_value(request, "grant_type").as_deref(),
            Some("urn:ietf:params:oauth:grant-type:device_code")
        );
        assert!(form_pairs(request)
            .iter()
            .all(|(key, _)| key != "client_secret"));
    }
    let user_request = &requests[5];
    assert_eq!(user_request.method.as_str(), "GET");
    assert_eq!(user_request.url.path(), "/user");
    let expected_authorization = format!("Bearer {ACCESS_TOKEN}");
    assert_eq!(
        header(user_request, "authorization"),
        Some(expected_authorization.as_str())
    );
    assert_eq!(
        header(user_request, "accept"),
        Some("application/vnd.github+json")
    );
    assert_eq!(
        header(user_request, "x-github-api-version"),
        Some("2026-03-10")
    );
    assert!(header(user_request, "user-agent").is_some_and(|value| value.contains("auth-test")));
    assert!(!format!("{user_request:?}").contains(ACCESS_TOKEN));
}

#[tokio::test]
async fn success_without_expiring_token_fields_is_stored_without_synthesizing_values() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_token_success(&h.transport, ACCESS_TOKEN, None, None, None);
    push_user_ok(&h.transport, ACCOUNT_ID, ACCOUNT_LOGIN);

    h.service.poll().await.expect("flow succeeds");
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), ACCESS_TOKEN);
    assert_eq!(credentials.refresh_token(), None);
    assert_eq!(credentials.expires_at(), None);
    assert_eq!(credentials.refresh_expires_at(), None);
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));
}

#[tokio::test]
async fn terminal_device_flow_errors_stop_polling_and_set_safe_state() {
    let cases = [
        (
            "expired_token",
            AuthErrorKind::ExpiredToken,
            "auth_expired_token",
        ),
        (
            "access_denied",
            AuthErrorKind::AccessDenied,
            "auth_access_denied",
        ),
        (
            "device_flow_disabled",
            AuthErrorKind::DeviceFlowDisabled,
            "auth_device_flow_disabled",
        ),
        (
            "incorrect_client_credentials",
            AuthErrorKind::InvalidClientCredentials,
            "auth_invalid_client_credentials",
        ),
        (
            "incorrect_device_code",
            AuthErrorKind::InvalidDeviceCode,
            "auth_invalid_device_code",
        ),
        (
            "bad_verification_code",
            AuthErrorKind::InvalidDeviceCode,
            "auth_invalid_device_code",
        ),
        (
            "unsupported_grant_type",
            AuthErrorKind::UnsupportedGrantType,
            "auth_unsupported_grant_type",
        ),
    ];

    for (code, expected_kind, expected_code) in cases {
        let h = Harness::new();
        push_device_code(&h.transport, 900, 5);
        h.service.start_device_flow().await.expect("start flow");
        push_oauth_error(&h.transport, code, None, None);
        let error = h.service.poll().await.expect_err(code);
        assert_eq!(error.kind(), expected_kind, "code {code}");
        assert_eq!(error.code(), expected_code, "code {code}");
        assert_eq!(h.service.status().last_error, Some(expected_kind));
        assert!(matches!(h.service.status().state, AuthState::Disconnected));
        assert_eq!(h.transport.request_count(), 2);
        assert_eq!(h.backend.store_calls(), 0);
        assert_eq!(h.service.poll().await, Err(AuthError::NoActiveFlow));
    }
}

#[tokio::test]
async fn unknown_oauth_error_is_terminal_and_sanitized() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_oauth_error(
        &h.transport,
        "unexpected_error",
        Some("failed with ghu_synthetic01 Bearer secret-value"),
        None,
    );
    let error = h.service.poll().await.expect_err("unknown error");
    match &error {
        AuthError::OAuthError { code, description } => {
            assert_eq!(code, "unexpected_error");
            let description = description.as_deref().expect("description");
            assert!(!description.contains(ACCESS_TOKEN));
            assert!(!description.contains("secret-value"));
            assert!(description.contains("[REDACTED]"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(h.transport.request_count(), 2);
    let formatted = format!("{error} {error:?}");
    assert!(!formatted.contains(ACCESS_TOKEN));
    assert!(!formatted.contains("secret-value"));
}

#[tokio::test]
async fn expires_in_deadline_stops_polling_and_caps_sleeps() {
    let h = Harness::new();
    push_device_code(&h.transport, 7, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_oauth_error(&h.transport, "authorization_pending", None, None);
    push_oauth_error(&h.transport, "authorization_pending", None, None);

    let error = h.service.poll().await.expect_err("expires");
    assert_eq!(error, AuthError::ExpiredToken);
    assert_eq!(
        h.time.sleeps(),
        vec![Duration::from_secs(5), Duration::from_secs(2)]
    );
    assert_eq!(h.transport.request_count(), 3);
    assert_eq!(
        h.service.status().last_error,
        Some(AuthErrorKind::ExpiredToken)
    );
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(h.service.poll().await, Err(AuthError::NoActiveFlow));
}

#[tokio::test]
async fn transient_errors_use_bounded_backoff_within_expiry_and_can_recover() {
    let mut config = common::default_config();
    config.api.retry = RetryPolicy {
        max_retries: 2,
        base_delay: Duration::from_secs(1),
        max_delay: Duration::from_secs(4),
        jitter: false,
        ..RetryPolicy::default()
    };
    let h = Harness::with_config(config);
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_status(&h.transport, 503, "unavailable");
    h.transport.push_error(TransportError::Network {
        message: "connection reset".to_string(),
    });
    push_token_success(&h.transport, ACCESS_TOKEN, None, Some(28_800), None);
    push_user_ok(&h.transport, ACCOUNT_ID, ACCOUNT_LOGIN);

    h.service
        .poll()
        .await
        .expect("recovers after transient errors");
    assert_eq!(
        h.time.sleeps(),
        vec![Duration::from_secs(1), Duration::from_secs(2)]
    );
    assert_eq!(h.backend.store_calls(), 1);
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));

    // Exhausting bounded retries returns a typed error and does not poll forever.
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_status(&h.transport, 503, "unavailable");
    push_status(&h.transport, 503, "unavailable");
    push_status(&h.transport, 503, "unavailable");
    let error = h.service.poll().await.expect_err("bounded retries");
    assert!(matches!(
        error,
        AuthError::Server {
            status: 503,
            attempts: 3,
            ..
        }
    ));
    assert_eq!(h.transport.request_count(), 4); // start + 3 polling attempts
    assert_eq!(
        h.time.sleeps(),
        vec![Duration::from_secs(1), Duration::from_secs(2)]
    );
}

#[tokio::test]
async fn transient_backoff_uses_jitter_when_enabled() {
    let mut config = common::default_config();
    config.api.retry = RetryPolicy {
        max_retries: 1,
        base_delay: Duration::from_secs(2),
        max_delay: Duration::from_secs(10),
        jitter: true,
        ..RetryPolicy::default()
    };
    let transport = Arc::new(github_api_client::MockTransport::new());
    let backend = common::MockSecretBackend::new();
    let store = Arc::new(secure_credentials::GitHubSecretStore::new(backend.clone()));
    let time = Arc::new(github_api_client::FakeTime::epoch(START_EPOCH));
    let service = common::build_service(
        config,
        Arc::clone(&transport),
        store,
        Arc::clone(&time),
        Arc::new(FixedJitter(0.0)),
    );
    push_device_code(&transport, 900, 5);
    service.start_device_flow().await.expect("start flow");
    push_status(&transport, 503, "unavailable");
    push_token_success(&transport, ACCESS_TOKEN, None, None, None);
    push_user_ok(&transport, ACCOUNT_ID, ACCOUNT_LOGIN);
    service.poll().await.expect("recover");
    // Equal jitter with FixedJitter(0.0): raw 2s -> half 1s.
    assert_eq!(time.sleeps(), vec![Duration::from_secs(1)]);
}

#[tokio::test]
async fn cancellation_stops_polling_and_enforces_single_in_flight_poll() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_oauth_error(&h.transport, "authorization_pending", None, None);
    h.time.set_block_sleeps(true);

    let service = h.service.clone();
    let poll_task = tokio::spawn(async move { service.poll().await });
    for _ in 0..200 {
        if h.transport.request_count() >= 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(h.transport.request_count(), 2);

    // A second concurrent poll is rejected instead of starting another request.
    assert_eq!(h.service.poll().await, Err(AuthError::InProgress));
    assert_eq!(h.transport.request_count(), 2);

    h.service.cancel();
    let result = tokio::time::timeout(Duration::from_secs(2), poll_task)
        .await
        .expect("poll task stops")
        .expect("poll task joins");
    assert_eq!(result, Err(AuthError::Cancelled));
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(h.transport.request_count(), 2);
    assert_eq!(h.service.poll().await, Err(AuthError::NoActiveFlow));
}

#[tokio::test]
async fn starting_a_second_flow_while_one_is_pending_is_rejected() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_device_code(&h.transport, 900, 5);
    let error = h
        .service
        .start_device_flow()
        .await
        .expect_err("in progress");
    assert_eq!(error, AuthError::InProgress);
    assert_eq!(h.transport.request_count(), 1);
}

#[tokio::test]
async fn verified_user_verification_failure_never_stores_tokens() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_token_success(&h.transport, ACCESS_TOKEN, None, Some(28_800), None);
    push_status(&h.transport, 401, r#"{"message":"Bad credentials"}"#);

    let error = h.service.poll().await.expect_err("verification fails");
    match &error {
        AuthError::UserVerificationFailed { kind, message } => {
            assert_eq!(*kind, github_auth::ErrorKind::Authentication);
            assert!(!message.contains(ACCESS_TOKEN));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(h.backend.store_calls(), 0);
    assert_eq!(h.backend.record_count(), 0);
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(
        h.service.status().last_error,
        Some(AuthErrorKind::UserVerificationFailed)
    );
    let formatted = format!("{error} {error:?}");
    assert!(!formatted.contains(ACCESS_TOKEN));

    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_token_success(&h.transport, ACCESS_TOKEN, None, None, None);
    push_user_ok(&h.transport, 0, "");
    let error = h.service.poll().await.expect_err("invalid user");
    assert!(matches!(error, AuthError::InvalidResponse(_)));
    assert_eq!(h.backend.store_calls(), 0);
}

#[tokio::test]
async fn keychain_unavailable_is_reported_without_plaintext_fallback() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start flow");
    push_token_success(&h.transport, ACCESS_TOKEN, None, Some(28_800), None);
    push_user_ok(&h.transport, ACCOUNT_ID, ACCOUNT_LOGIN);
    h.backend.fail_store(SecretStoreError::Unavailable);

    let error = h.service.poll().await.expect_err("keychain unavailable");
    assert_eq!(error, AuthError::SecretStore(SecretStoreError::Unavailable));
    assert!(error.is_keychain_unavailable());
    assert_eq!(error.code(), "secret_store_unavailable");
    assert_eq!(
        h.service.status().last_error,
        Some(AuthErrorKind::KeychainUnavailable)
    );
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(h.backend.record_count(), 0);
    assert!(h.service.token_provider().is_none());
}

#[tokio::test]
async fn restart_restores_connected_account_from_secret_store_only() {
    let h = Harness::new();
    h.connect_via_device_flow().await;
    let requests_before = h.transport.request_count();

    let restarted = h.restarted();
    assert!(matches!(restarted.status().state, AuthState::Disconnected));

    assert!(restarted
        .restore_account(ACCOUNT_ID, Some(ACCOUNT_LOGIN.to_string()))
        .await
        .expect("restore"));
    assert_eq!(h.transport.request_count(), requests_before);
    let status = restarted.status();
    assert!(matches!(status.state, AuthState::Connected { .. }));
    assert_eq!(
        status.account().map(|account| account.account_id),
        Some(ACCOUNT_ID)
    );
    assert_eq!(
        status
            .account()
            .and_then(|account| account.login.as_deref()),
        Some(ACCOUNT_LOGIN)
    );
    let provider = restarted.token_provider().expect("provider restored");
    assert_eq!(provider.cache_namespace(), format!("account-{ACCOUNT_ID}"));
    assert!(provider.token().is_some());
    let status_json = serde_json::to_string(&status).unwrap();
    assert!(!status_json.contains(ACCESS_TOKEN));
    assert!(!status_json.contains(REFRESH_TOKEN));
    assert!(!status_json.contains(DEVICE_CODE));

    let other = h.restarted();
    assert!(!other
        .restore_account(999_999, None)
        .await
        .expect("missing account loads as None"));
    assert!(matches!(other.status().state, AuthState::Disconnected));
    assert_eq!(h.backend.record_count(), 1);
}

#[tokio::test]
async fn secret_store_load_errors_are_mapped_and_redacted() {
    let h = Harness::new();
    h.backend.fail_load(SecretStoreError::AccessDenied);
    let error = h
        .service
        .restore_account(ACCOUNT_ID, None)
        .await
        .expect_err("denied");
    assert_eq!(
        error,
        AuthError::SecretStore(SecretStoreError::AccessDenied)
    );
    assert!(error.is_keychain_unavailable());
    assert_eq!(
        h.service.status().last_error,
        Some(AuthErrorKind::KeychainUnavailable)
    );
}

#[tokio::test]
async fn transport_without_keychain_secret_invariants() {
    // OAuth transport debug/request debug never expose device codes/tokens.
    let transport = Arc::new(github_api_client::MockTransport::new());
    let oauth = GitHubOAuthTransport::new(
        &url::Url::parse("https://github.com").unwrap(),
        "github-desktop-widget-auth-test/0.1",
        Duration::from_secs(30),
        transport.clone(),
    )
    .expect("oauth transport");
    let debug = format!("{oauth:?}");
    assert!(!debug.contains("client_secret"));
    push_token_success(
        &transport,
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        Some(10),
        Some(20),
    );
    let response: OAuthResponse = oauth
        .poll_access_token(CLIENT_ID, DEVICE_CODE)
        .await
        .expect("response");
    assert_eq!(response.status(), 200);
    let request = transport.requests().pop().expect("request");
    assert!(!format!("{request:?}").contains(DEVICE_CODE));
    assert!(!format!("{request:?}").contains(ACCESS_TOKEN));
    assert!(!body_string(&request).contains("client_secret"));
}

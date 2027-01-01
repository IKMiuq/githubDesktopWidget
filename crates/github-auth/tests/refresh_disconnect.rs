mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{
    body_string, form_pairs, form_value, header, push_device_code, push_oauth_error, push_status,
    push_token_success, push_user_ok, Harness, ACCESS_TOKEN, ACCOUNT_ID, ACCOUNT_LOGIN, CLIENT_ID,
    NEW_ACCESS_TOKEN, NEW_REFRESH_TOKEN, REFRESH_TOKEN, START_EPOCH,
};
use github_api_client::{
    ClientConfig, ClientDependencies, GitHubClient, TokenProvider, TransportError,
};
use github_auth::{AuthError, AuthErrorKind, AuthState, ReauthReason};
use secure_credentials::{SecretStore, SecretStoreError};

fn expired_refresh_credentials() -> (Option<u64>, Option<u64>) {
    (
        Some(START_EPOCH.saturating_sub(10)),
        Some(START_EPOCH + 1_000_000),
    )
}

async fn connected_expired(h: &Harness) {
    let (expires_at, refresh_expires_at) = expired_refresh_credentials();
    h.restore_with_credentials(
        ACCOUNT_ID,
        Some(ACCOUNT_LOGIN),
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        expires_at,
        refresh_expires_at,
    )
    .await;
}

#[tokio::test]
async fn ensure_fresh_token_refreshes_without_client_secret_rotates_and_replaces_atomically() {
    let h = Harness::new();
    connected_expired(&h).await;
    let store_calls_before = h.backend.store_calls();
    push_token_success(
        &h.transport,
        NEW_ACCESS_TOKEN,
        Some(NEW_REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );

    h.service
        .ensure_fresh_token()
        .await
        .expect("refresh succeeds");

    let requests = h.transport.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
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
        form_value(request, "grant_type").as_deref(),
        Some("refresh_token")
    );
    assert_eq!(
        form_value(request, "refresh_token").as_deref(),
        Some(REFRESH_TOKEN)
    );
    assert!(form_pairs(request)
        .iter()
        .all(|(key, _)| key != "client_secret"));
    assert!(!body_string(request).contains("client_secret"));

    assert_eq!(h.backend.store_calls(), store_calls_before + 1);
    assert_eq!(h.backend.record_count(), 1);
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), NEW_ACCESS_TOKEN);
    assert_eq!(credentials.refresh_token(), Some(NEW_REFRESH_TOKEN));
    assert_eq!(credentials.expires_at(), Some(START_EPOCH + 28_800));
    assert_eq!(
        credentials.refresh_expires_at(),
        Some(START_EPOCH + 15_897_600)
    );
    let raw_record = h
        .backend
        .raw_record(&ACCOUNT_ID.to_string())
        .expect("raw record");
    let raw_text = String::from_utf8_lossy(&raw_record);
    assert!(!raw_text.contains(ACCESS_TOKEN));
    assert!(!raw_text.contains(REFRESH_TOKEN));
    assert!(raw_text.contains(NEW_ACCESS_TOKEN));
    assert!(raw_text.contains(NEW_REFRESH_TOKEN));

    // The refreshed token is used by the TokenProvider/API client.
    let provider = h.service.token_provider().expect("provider");
    let tokens: Arc<dyn TokenProvider> = Arc::new(provider);
    let client = GitHubClient::from_parts(
        ClientConfig::new(),
        ClientDependencies::new(h.transport.clone(), tokens),
    );
    push_user_ok(&h.transport, ACCOUNT_ID, ACCOUNT_LOGIN);
    client.get_authenticated_user().await.expect("user request");
    let last = h.transport.requests().pop().expect("request");
    let expected = format!("Bearer {NEW_ACCESS_TOKEN}");
    assert_eq!(header(&last, "authorization"), Some(expected.as_str()));

    // A subsequent forced refresh uses the rotated refresh token, not the old one.
    push_token_success(
        &h.transport,
        "ghu_synthetic03",
        Some("ghr_synthetic03"),
        Some(28_800),
        Some(15_897_600),
    );
    h.service
        .refresh_after_unauthorized()
        .await
        .expect("forced rotation");
    let last_refresh = h
        .transport
        .requests()
        .into_iter()
        .rev()
        .find(|request| request.url.path() == "/login/oauth/access_token")
        .expect("refresh request");
    assert_eq!(
        form_value(&last_refresh, "refresh_token").as_deref(),
        Some(NEW_REFRESH_TOKEN)
    );
    let rotated = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(rotated.access_token(), "ghu_synthetic03");
    assert_eq!(rotated.refresh_token(), Some("ghr_synthetic03"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refresh_is_single_flight_for_concurrent_callers() {
    let h = Harness::new();
    connected_expired(&h).await;
    let store_calls_before = h.backend.store_calls();
    push_token_success(
        &h.transport,
        NEW_ACCESS_TOKEN,
        Some(NEW_REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );

    let service_a = h.service.clone();
    let service_b = h.service.clone();
    let (first, second) = tokio::join!(
        service_a.ensure_fresh_token(),
        service_b.ensure_fresh_token()
    );
    first.expect("first refresh");
    second.expect("second refresh sees fresh token");
    assert_eq!(h.transport.request_count(), 1);
    assert_eq!(h.backend.store_calls(), store_calls_before + 1);
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), NEW_ACCESS_TOKEN);
}

#[tokio::test]
async fn bad_refresh_token_moves_to_reauth_and_preserves_stored_state_until_disconnect() {
    let h = Harness::new();
    connected_expired(&h).await;
    push_oauth_error(&h.transport, "bad_refresh_token", None, None);

    let error = h
        .service
        .ensure_fresh_token()
        .await
        .expect_err("bad refresh");
    assert_eq!(
        error,
        AuthError::ReauthRequired {
            reason: ReauthReason::BadRefreshToken
        }
    );
    assert!(error.requires_reauth());
    assert_eq!(error.code(), "auth_required");
    let status = h.service.status();
    assert!(matches!(status.state, AuthState::ReauthRequired { .. }));
    assert_eq!(status.last_error, Some(AuthErrorKind::ReauthRequired));
    assert_eq!(
        match &status.state {
            AuthState::ReauthRequired { account } => account.as_ref().map(|a| a.account_id),
            _ => None,
        },
        Some(ACCOUNT_ID)
    );
    assert!(h.service.token_provider().is_none());
    assert_eq!(h.transport.request_count(), 1);
    assert_eq!(h.backend.record_count(), 1);

    // Calling refresh again does not create a 401/refresh loop.
    let second = h
        .service
        .refresh_after_unauthorized()
        .await
        .expect_err("still reauth");
    assert_eq!(
        second,
        AuthError::ReauthRequired {
            reason: ReauthReason::BadRefreshToken
        }
    );
    assert_eq!(h.transport.request_count(), 1);

    // Re-auth via Device Flow preserves the account while authorizing and
    // replaces the keychain record after success.
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("reauth start");
    assert!(matches!(
        h.service.status().state,
        AuthState::Authorizing { .. }
    ));
    push_token_success(
        &h.transport,
        NEW_ACCESS_TOKEN,
        Some(NEW_REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );
    push_user_ok(&h.transport, ACCOUNT_ID, ACCOUNT_LOGIN);
    let account = h.service.poll().await.expect("reauth success");
    assert_eq!(account.account_id, ACCOUNT_ID);
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));
    assert!(!h.service.status().requires_reauth());
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), NEW_ACCESS_TOKEN);
    assert_eq!(credentials.refresh_token(), Some(NEW_REFRESH_TOKEN));
    assert!(h.service.token_provider().is_some());
}

#[tokio::test]
async fn missing_or_expired_refresh_token_requires_reauth_without_network() {
    let h = Harness::new();
    h.restore_with_credentials(
        ACCOUNT_ID,
        Some(ACCOUNT_LOGIN),
        ACCESS_TOKEN,
        None,
        Some(START_EPOCH.saturating_sub(10)),
        None,
    )
    .await;
    let error = h
        .service
        .ensure_fresh_token()
        .await
        .expect_err("missing refresh");
    assert_eq!(
        error,
        AuthError::ReauthRequired {
            reason: ReauthReason::RefreshTokenMissing
        }
    );
    assert_eq!(h.transport.request_count(), 0);
    assert!(matches!(
        h.service.status().state,
        AuthState::ReauthRequired { .. }
    ));
    assert!(h.service.token_provider().is_none());

    let h = Harness::new();
    h.restore_with_credentials(
        ACCOUNT_ID,
        Some(ACCOUNT_LOGIN),
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        Some(START_EPOCH.saturating_sub(10)),
        Some(START_EPOCH.saturating_sub(1)),
    )
    .await;
    let error = h
        .service
        .ensure_fresh_token()
        .await
        .expect_err("expired refresh");
    assert_eq!(
        error,
        AuthError::ReauthRequired {
            reason: ReauthReason::RefreshTokenExpired
        }
    );
    assert_eq!(h.transport.request_count(), 0);
    assert!(matches!(
        h.service.status().state,
        AuthState::ReauthRequired { .. }
    ));
}

#[tokio::test]
async fn refresh_http_400_401_requires_reauth_without_retry() {
    for status in [400, 401] {
        let h = Harness::new();
        connected_expired(&h).await;
        push_status(&h.transport, status, "unauthorized");
        let error = h.service.ensure_fresh_token().await.expect_err("reauth");
        assert_eq!(
            error,
            AuthError::ReauthRequired {
                reason: ReauthReason::Unauthorized
            }
        );
        assert_eq!(h.transport.request_count(), 1);
        assert!(matches!(
            h.service.status().state,
            AuthState::ReauthRequired { .. }
        ));
        assert!(h.service.token_provider().is_none());
    }
}

#[tokio::test]
async fn refresh_5xx_uses_bounded_retry_and_does_not_mark_reauth_on_transient_failure() {
    let h = Harness::new();
    connected_expired(&h).await;
    let store_calls_before = h.backend.store_calls();
    push_status(&h.transport, 503, "unavailable");
    push_token_success(
        &h.transport,
        NEW_ACCESS_TOKEN,
        Some(NEW_REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );
    h.service.ensure_fresh_token().await.expect("recover");
    assert_eq!(h.time.sleeps(), vec![Duration::from_secs(1)]);
    assert_eq!(h.transport.request_count(), 2);
    assert_eq!(h.backend.store_calls(), store_calls_before + 1);
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));

    let h = Harness::new();
    connected_expired(&h).await;
    let store_calls_before = h.backend.store_calls();
    push_status(&h.transport, 503, "unavailable");
    push_status(&h.transport, 503, "unavailable");
    push_status(&h.transport, 503, "unavailable");
    let error = h.service.ensure_fresh_token().await.expect_err("exhausted");
    assert!(matches!(
        error,
        AuthError::Server {
            status: 503,
            attempts: 3,
            ..
        }
    ));
    assert_eq!(h.transport.request_count(), 3);
    assert_eq!(
        h.time.sleeps(),
        vec![Duration::from_secs(1), Duration::from_secs(2)]
    );
    assert_eq!(h.backend.store_calls(), store_calls_before);
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));
    assert_eq!(h.service.status().last_error, Some(AuthErrorKind::Server));
    assert!(h.service.token_provider().is_some());
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), ACCESS_TOKEN);
    assert_eq!(credentials.refresh_token(), Some(REFRESH_TOKEN));
}

#[tokio::test]
async fn refresh_transport_error_is_sanitized() {
    let h = Harness::new();
    connected_expired(&h).await;
    h.transport.push_error(TransportError::Network {
        message: format!("failed with {REFRESH_TOKEN} Bearer secret-value"),
    });
    h.transport.push_error(TransportError::Network {
        message: format!("failed with {REFRESH_TOKEN} Bearer secret-value"),
    });
    h.transport.push_error(TransportError::Network {
        message: format!("failed with {REFRESH_TOKEN} Bearer secret-value"),
    });
    let error = h.service.ensure_fresh_token().await.expect_err("network");
    match &error {
        AuthError::Network { message, attempts } => {
            assert_eq!(*attempts, 3);
            assert!(!message.contains(REFRESH_TOKEN));
            assert!(!message.contains("secret-value"));
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let formatted = format!("{error} {error:?}");
    assert!(!formatted.contains(REFRESH_TOKEN));
    assert!(!formatted.contains("secret-value"));
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));
    assert!(!h.service.status().requires_reauth());
}

#[tokio::test]
async fn refresh_unknown_oauth_error_description_is_sanitized() {
    let h = Harness::new();
    connected_expired(&h).await;
    push_oauth_error(
        &h.transport,
        "temporary_failure",
        Some("refresh failed for ghr_synthetic01 Bearer secret-value"),
        None,
    );
    let error = h
        .service
        .ensure_fresh_token()
        .await
        .expect_err("oauth error");
    match &error {
        AuthError::OAuthError { code, description } => {
            assert_eq!(code, "temporary_failure");
            let description = description.as_deref().expect("description");
            assert!(!description.contains(REFRESH_TOKEN));
            assert!(!description.contains("secret-value"));
            assert!(description.contains("[REDACTED]"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(matches!(
        h.service.status().state,
        AuthState::Connected { .. }
    ));
    let formatted = format!("{error} {error:?}");
    assert!(!formatted.contains(REFRESH_TOKEN));
}

#[tokio::test]
async fn refresh_after_unauthorized_forces_one_refresh_then_reauth_on_failure() {
    let h = Harness::new();
    h.restore_with_credentials(
        ACCOUNT_ID,
        Some(ACCOUNT_LOGIN),
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        Some(START_EPOCH + 28_800),
        Some(START_EPOCH + 1_000_000),
    )
    .await;
    push_token_success(
        &h.transport,
        NEW_ACCESS_TOKEN,
        Some(NEW_REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );
    h.service
        .refresh_after_unauthorized()
        .await
        .expect("forced refresh");
    assert_eq!(h.transport.request_count(), 1);
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), NEW_ACCESS_TOKEN);

    push_oauth_error(&h.transport, "bad_refresh_token", None, None);
    let error = h
        .service
        .refresh_after_unauthorized()
        .await
        .expect_err("revoked");
    assert_eq!(
        error,
        AuthError::ReauthRequired {
            reason: ReauthReason::BadRefreshToken
        }
    );
    assert!(matches!(
        h.service.status().state,
        AuthState::ReauthRequired { .. }
    ));
    assert!(h.service.token_provider().is_none());
    assert_eq!(h.transport.request_count(), 2);

    let again = h
        .service
        .refresh_after_unauthorized()
        .await
        .expect_err("no loop");
    assert_eq!(
        again,
        AuthError::ReauthRequired {
            reason: ReauthReason::BadRefreshToken
        }
    );
    assert_eq!(h.transport.request_count(), 2);
}

#[tokio::test]
async fn disconnect_deletes_credentials_cancels_flow_and_never_calls_revoke_endpoints() {
    let h = Harness::new();
    let account = h.connect_via_device_flow().await;
    assert_eq!(account.account_id, ACCOUNT_ID);

    // Start a pending re-auth flow; Disconnect must cancel it.
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("pending flow");
    assert!(matches!(
        h.service.status().state,
        AuthState::Authorizing { .. }
    ));

    let removed = h.service.disconnect().await.expect("disconnect");
    assert_eq!(removed.map(|value| value.account_id), Some(ACCOUNT_ID));
    assert_eq!(h.backend.delete_calls(), 1);
    assert_eq!(h.backend.record_count(), 0);
    assert!(h.store.load(ACCOUNT_ID).expect("load").is_none());
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(h.service.status().last_error, None);
    assert!(h.service.token_provider().is_none());
    assert_eq!(h.service.poll().await, Err(AuthError::NoActiveFlow));

    for request in h.transport.requests() {
        assert_ne!(request.method.as_str(), "DELETE");
        assert!(!request.url.as_str().contains("/applications/"));
    }
    assert!(h
        .transport
        .requests()
        .iter()
        .all(|request| request.url.path() != "/login/oauth/access_token"
            || form_pairs(request)
                .iter()
                .all(|(key, _)| key != "client_secret")));

    // Idempotent second Disconnect and restart cannot restore deleted tokens.
    assert_eq!(h.service.disconnect().await.expect("idempotent"), None);
    assert_eq!(h.backend.delete_calls(), 1);
    let restarted = h.restarted();
    assert!(!restarted
        .restore_account(ACCOUNT_ID, None)
        .await
        .expect("missing"));
    assert!(matches!(restarted.status().state, AuthState::Disconnected));
}

#[tokio::test]
async fn disconnect_keychain_error_still_clears_memory_and_can_be_retried() {
    let h = Harness::new();
    h.connect_via_device_flow().await;
    h.backend.fail_delete(SecretStoreError::AccessDenied);
    let error = h.service.disconnect().await.expect_err("delete denied");
    assert_eq!(
        error,
        AuthError::SecretStore(SecretStoreError::AccessDenied)
    );
    assert!(error.is_keychain_unavailable());
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(
        h.service.status().last_error,
        Some(AuthErrorKind::KeychainUnavailable)
    );
    assert!(h.service.token_provider().is_none());
    assert_eq!(h.backend.record_count(), 1);

    h.backend.clear_fail_delete();
    let removed = h.service.disconnect().await.expect("retry delete");
    assert_eq!(removed.map(|account| account.account_id), Some(ACCOUNT_ID));
    assert_eq!(h.backend.record_count(), 0);
    assert_eq!(h.service.status().last_error, None);
}

#[tokio::test]
async fn disconnect_cancels_in_flight_refresh_and_does_not_restore_tokens() {
    let h = Harness::new();
    connected_expired(&h).await;
    push_status(&h.transport, 503, "unavailable");
    h.time.set_block_sleeps(true);

    let service = h.service.clone();
    let refresh_task = tokio::spawn(async move { service.ensure_fresh_token().await });
    for _ in 0..200 {
        if h.transport.request_count() >= 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    assert_eq!(h.transport.request_count(), 1);

    let removed = h.service.disconnect().await.expect("disconnect");
    assert_eq!(removed.map(|account| account.account_id), Some(ACCOUNT_ID));
    let result = tokio::time::timeout(Duration::from_secs(2), refresh_task)
        .await
        .expect("refresh stops")
        .expect("refresh joins");
    assert_eq!(result, Err(AuthError::Cancelled));
    assert!(matches!(h.service.status().state, AuthState::Disconnected));
    assert_eq!(h.service.status().last_error, None);
    assert_eq!(h.backend.record_count(), 0);
    assert!(h.service.token_provider().is_none());
}

#[tokio::test]
async fn refresh_skew_triggers_refresh_before_expiry() {
    let h = Harness::new();
    h.restore_with_credentials(
        ACCOUNT_ID,
        Some(ACCOUNT_LOGIN),
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        Some(START_EPOCH + 30),
        Some(START_EPOCH + 1_000_000),
    )
    .await;
    push_token_success(
        &h.transport,
        NEW_ACCESS_TOKEN,
        Some(NEW_REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );
    h.service
        .ensure_fresh_token()
        .await
        .expect("refresh within skew");
    assert_eq!(h.transport.request_count(), 1);
    let credentials = h.store.load(ACCOUNT_ID).expect("load").expect("stored");
    assert_eq!(credentials.access_token(), NEW_ACCESS_TOKEN);
}

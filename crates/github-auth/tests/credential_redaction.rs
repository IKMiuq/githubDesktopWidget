mod common;

use common::{
    push_device_code, push_oauth_error, push_token_success, push_user_ok, Harness, ACCESS_TOKEN,
    ACCOUNT_ID, DEVICE_CODE, REFRESH_TOKEN,
};
use github_auth::{AuthError, AuthState};
use secure_credentials::SecretStore;

fn assert_no_secrets(label: &str, value: &str) {
    for secret in [
        ACCESS_TOKEN,
        REFRESH_TOKEN,
        DEVICE_CODE,
        "secret-value",
        "client_secret",
    ] {
        assert!(
            !value.contains(secret),
            "{label} leaked synthetic secret marker {secret}"
        );
    }
}

#[tokio::test]
async fn credential_redaction_checks_for_all_public_surfaces() {
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    let prompt = h.service.start_device_flow().await.expect("start");
    assert_no_secrets("prompt debug", &format!("{prompt:?}"));
    assert_no_secrets("prompt json", &serde_json::to_string(&prompt).unwrap());
    let authorizing = h.service.status();
    assert!(matches!(authorizing.state, AuthState::Authorizing { .. }));
    assert_no_secrets("authorizing status debug", &format!("{authorizing:?}"));
    assert_no_secrets(
        "authorizing status json",
        &serde_json::to_string(&authorizing).unwrap(),
    );

    push_token_success(
        &h.transport,
        ACCESS_TOKEN,
        Some(REFRESH_TOKEN),
        Some(28_800),
        Some(15_897_600),
    );
    push_user_ok(&h.transport, ACCOUNT_ID, "octocat");
    h.service.poll().await.expect("connected");

    let status = h.service.status();
    assert_no_secrets("status debug", &format!("{status:?}"));
    let status_json = serde_json::to_string(&status).unwrap();
    assert_no_secrets("status json", &status_json);
    for forbidden_key in [
        "access_token",
        "refresh_token",
        "device_code",
        "client_secret",
    ] {
        assert!(!status_json.contains(forbidden_key));
    }
    assert_no_secrets("service debug", &format!("{:?}", h.service));

    let provider = h.service.token_provider().expect("provider");
    assert_no_secrets("provider debug", &format!("{provider:?}"));
    let token = github_api_client::TokenProvider::token(&provider).expect("token");
    assert_no_secrets("secret token display", &format!("{token} {token:?}"));

    let credentials = h.store.load(ACCOUNT_ID).unwrap().unwrap();
    assert_no_secrets("credentials debug", &format!("{credentials:?}"));
    let raw_record = h
        .backend
        .raw_record(&ACCOUNT_ID.to_string())
        .expect("raw keychain record");
    let raw_store = String::from_utf8_lossy(&raw_record);
    // The OS secret store record is the single allowed location for tokens.
    assert!(raw_store.contains(ACCESS_TOKEN));
    assert!(raw_store.contains(REFRESH_TOKEN));

    for request in h.transport.requests() {
        assert_no_secrets("request debug", &format!("{request:?}"));
    }

    // Errors derived from server/transport text are sanitized too.
    let h = Harness::new();
    push_device_code(&h.transport, 900, 5);
    h.service.start_device_flow().await.expect("start");
    push_oauth_error(
        &h.transport,
        "temporary_failure",
        Some("failed with ghu_synthetic01 ghr_synthetic01 Bearer secret-value"),
        None,
    );
    let error = h.service.poll().await.expect_err("oauth error");
    assert!(matches!(error, AuthError::OAuthError { .. }));
    assert_no_secrets("error display", &format!("{error}"));
    assert_no_secrets("error debug", &format!("{error:?}"));
    let status = h.service.status();
    assert_no_secrets("error status debug", &format!("{status:?}"));
    assert_no_secrets(
        "error status json",
        &serde_json::to_string(&status).unwrap(),
    );
}

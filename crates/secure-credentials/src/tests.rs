use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::keyring_backend::map_keyring_error;
use crate::{
    account_key, GitHubCredentials, GitHubSecretStore, KeyringBackend, KeyringSecretStore,
    SecretBackend, SecretStore, SecretStoreError, CREDENTIALS_SCHEMA_VERSION, KEYRING_SERVICE_NAME,
};

#[derive(Default)]
struct MockState {
    entries: BTreeMap<String, Vec<u8>>,
    fail_store: Option<SecretStoreError>,
    fail_load: Option<SecretStoreError>,
    fail_delete: Option<SecretStoreError>,
    store_calls: usize,
    load_calls: usize,
    delete_calls: usize,
}

#[derive(Default)]
struct MockSecretBackend {
    state: Mutex<MockState>,
}

impl MockSecretBackend {
    fn new() -> Self {
        Self::default()
    }

    fn with_store_error(error: SecretStoreError) -> Self {
        let backend = Self::default();
        backend.state.lock().unwrap().fail_store = Some(error);
        backend
    }

    fn seed_raw(&self, account: &str, payload: &[u8]) {
        self.state
            .lock()
            .unwrap()
            .entries
            .insert(account.to_owned(), payload.to_vec());
    }

    fn fail_load(&self, error: SecretStoreError) {
        self.state.lock().unwrap().fail_load = Some(error);
    }

    fn fail_delete(&self, error: SecretStoreError) {
        self.state.lock().unwrap().fail_delete = Some(error);
    }

    fn entries(&self) -> Vec<(String, Vec<u8>)> {
        self.state
            .lock()
            .unwrap()
            .entries
            .iter()
            .map(|(account, payload)| (account.clone(), payload.clone()))
            .collect()
    }

    fn entry_count(&self) -> usize {
        self.state.lock().unwrap().entries.len()
    }

    fn store_calls(&self) -> usize {
        self.state.lock().unwrap().store_calls
    }

    fn load_calls(&self) -> usize {
        self.state.lock().unwrap().load_calls
    }

    fn delete_calls(&self) -> usize {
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
        state.entries.insert(account.to_owned(), payload.to_vec());
        Ok(())
    }

    fn load_raw(&self, account: &str) -> Result<Option<Vec<u8>>, SecretStoreError> {
        let mut state = self.state.lock().unwrap();
        state.load_calls += 1;
        if let Some(error) = state.fail_load.clone() {
            return Err(error);
        }
        Ok(state.entries.get(account).cloned())
    }

    fn delete_raw(&self, account: &str) -> Result<(), SecretStoreError> {
        let mut state = self.state.lock().unwrap();
        state.delete_calls += 1;
        if let Some(error) = state.fail_delete.clone() {
            return Err(error);
        }
        state.entries.remove(account);
        Ok(())
    }
}

fn test_access_token(tag: &str) -> String {
    format!("test-access-{tag}-not-a-real-token")
}

fn test_refresh_token(tag: &str) -> String {
    format!("test-refresh-{tag}-not-a-real-token")
}

fn sample_credentials(account_id: u64, tag: &str) -> GitHubCredentials {
    GitHubCredentials::new(
        account_id,
        test_access_token(tag),
        Some(test_refresh_token(tag)),
        Some(1_900_000_000),
        Some(1_950_000_000),
    )
    .expect("valid test credentials")
}

#[test]
fn store_then_load_round_trips_all_fields() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let credentials = sample_credentials(77, "roundtrip");

    store.store(&credentials).expect("store succeeds");
    let loaded = store
        .load(77)
        .expect("load succeeds")
        .expect("credentials are present");

    assert_eq!(loaded.account_id(), 77);
    assert_eq!(loaded.access_token(), credentials.access_token());
    assert_eq!(loaded.refresh_token(), credentials.refresh_token());
    assert_eq!(loaded.expires_at(), Some(1_900_000_000));
    assert_eq!(loaded.refresh_expires_at(), Some(1_950_000_000));
    assert_eq!(store.backend().entry_count(), 1);

    let entries = store.backend().entries();
    let (account, payload) = &entries[0];
    assert_eq!(account, "77");
    let record: serde_json::Value = serde_json::from_slice(payload).expect("valid JSON record");
    assert_eq!(record["v"], CREDENTIALS_SCHEMA_VERSION);
    assert_eq!(record["account_id"], 77);
    assert_eq!(record["refresh_expires_at"], 1_950_000_000);
    assert_eq!(record.as_object().expect("JSON object").len(), 6);
}

#[test]
fn credentials_without_refresh_token_round_trip() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let credentials = GitHubCredentials::new(78, test_access_token("no-refresh"), None, None, None)
        .expect("valid test credentials");

    store.store(&credentials).expect("store succeeds");
    let loaded = store
        .load(78)
        .expect("load succeeds")
        .expect("credentials are present");

    assert_eq!(loaded.access_token(), credentials.access_token());
    assert_eq!(loaded.refresh_token(), None);
    assert_eq!(loaded.expires_at(), None);
    assert_eq!(loaded.refresh_expires_at(), None);
}

#[test]
fn store_replaces_single_record_atomically_for_rotation() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let old = sample_credentials(42, "old");
    let new = sample_credentials(42, "new");

    store.store(&old).expect("old store succeeds");
    store.store(&new).expect("rotation store succeeds");

    assert_eq!(store.backend().entry_count(), 1);
    let loaded = store
        .load(42)
        .expect("load succeeds")
        .expect("credentials are present");
    assert_eq!(loaded.access_token(), new.access_token());
    assert_eq!(loaded.refresh_token(), new.refresh_token());

    let payload = &store.backend().entries()[0].1;
    assert!(!contains_bytes(payload, old.access_token().as_bytes()));
    assert!(contains_bytes(payload, new.access_token().as_bytes()));
    assert_eq!(store.backend().store_calls(), 2);
}

#[test]
fn credentials_are_isolated_by_numeric_account_id() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let first = sample_credentials(101, "first");
    let second = sample_credentials(202, "second");

    store.store(&first).expect("store first succeeds");
    store.store(&second).expect("store second succeeds");
    assert_eq!(store.backend().entry_count(), 2);

    assert_eq!(
        store.load(101).unwrap().unwrap().access_token(),
        first.access_token()
    );
    assert_eq!(
        store.load(202).unwrap().unwrap().access_token(),
        second.access_token()
    );

    store.delete(101).expect("delete first succeeds");
    assert!(store.load(101).unwrap().is_none());
    assert_eq!(
        store.load(202).unwrap().unwrap().access_token(),
        second.access_token()
    );
    assert_eq!(store.backend().entry_count(), 1);
}

#[test]
fn load_missing_returns_none_without_creating_an_entry() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());

    assert!(store.load(999).expect("load succeeds").is_none());
    assert_eq!(store.backend().entry_count(), 0);
    assert_eq!(store.backend().load_calls(), 1);
}

#[test]
fn delete_removes_credentials_and_is_idempotent_for_disconnect() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let credentials = sample_credentials(5, "disconnect");
    store.store(&credentials).expect("store succeeds");

    store.delete(5).expect("disconnect delete succeeds");
    assert!(store.load(5).expect("load succeeds").is_none());
    assert_eq!(store.backend().entry_count(), 0);

    store
        .delete(5)
        .expect("second disconnect delete is a no-op");
    assert_eq!(store.backend().delete_calls(), 2);
}

#[test]
fn store_unavailable_is_reported_without_plaintext_fallback() {
    let store = GitHubSecretStore::new(MockSecretBackend::with_store_error(
        SecretStoreError::Unavailable,
    ));
    let credentials = sample_credentials(11, "unavailable");

    let error = store.store(&credentials).expect_err("store must fail");
    assert_eq!(error, SecretStoreError::Unavailable);
    assert_eq!(error.code(), "secret_store_unavailable");
    assert_eq!(store.backend().entry_count(), 0);
    assert_eq!(store.backend().store_calls(), 1);
}

#[test]
fn load_access_denied_is_reported() {
    let backend = MockSecretBackend::new();
    let store = GitHubSecretStore::new(backend);
    store
        .store(&sample_credentials(12, "denied"))
        .expect("store succeeds");
    store.backend().fail_load(SecretStoreError::AccessDenied);

    let error = store.load(12).expect_err("load must fail");
    assert_eq!(error, SecretStoreError::AccessDenied);
    assert_eq!(error.code(), "secret_store_access_denied");
}

#[test]
fn delete_platform_failure_is_reported() {
    let backend = MockSecretBackend::new();
    let store = GitHubSecretStore::new(backend);
    store
        .store(&sample_credentials(13, "delete-failure"))
        .expect("store succeeds");
    store
        .backend()
        .fail_delete(SecretStoreError::PlatformFailure);

    let error = store.delete(13).expect_err("delete must fail");
    assert_eq!(error, SecretStoreError::PlatformFailure);
    assert_eq!(error.code(), "secret_store_platform_failure");
    assert_eq!(store.backend().entry_count(), 1);
}

#[test]
fn invalid_credentials_are_rejected_before_touching_the_backend() {
    assert!(matches!(
        GitHubCredentials::new(0, test_access_token("zero-id"), None, None, None),
        Err(SecretStoreError::InvalidCredentials(_))
    ));
    assert!(matches!(
        GitHubCredentials::new(1, "", None, None, None),
        Err(SecretStoreError::InvalidCredentials(_))
    ));
    assert!(matches!(
        GitHubCredentials::new(
            1,
            test_access_token("empty-refresh"),
            Some(String::new()),
            None,
            None
        ),
        Err(SecretStoreError::InvalidCredentials(_))
    ));
    assert!(matches!(
        GitHubCredentials::new(1, "token\nwith-newline", None, None, None),
        Err(SecretStoreError::InvalidCredentials(_))
    ));

    let store = GitHubSecretStore::new(MockSecretBackend::new());
    assert!(matches!(
        store.load(0),
        Err(SecretStoreError::InvalidCredentials(_))
    ));
    assert!(matches!(
        store.delete(0),
        Err(SecretStoreError::InvalidCredentials(_))
    ));
    assert_eq!(store.backend().store_calls(), 0);
    assert_eq!(store.backend().load_calls(), 0);
    assert_eq!(store.backend().delete_calls(), 0);
}

#[test]
fn corrupted_stored_payload_is_reported_without_leaking_secret_bytes() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let secret = test_access_token("corrupted-payload");
    let truncated = format!(r#"{{"v":1,"access_token":"{secret}""#);
    store.backend().seed_raw("20", truncated.as_bytes());

    let error = store.load(20).expect_err("corrupted record must fail");
    assert_eq!(error, SecretStoreError::InvalidStoredData);
    assert_no_secret_in_error(&error, &secret);
}

#[test]
fn record_with_defaulted_optional_fields_is_accepted() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let secret = test_access_token("defaults");
    store.backend().seed_raw(
        "21",
        format!(r#"{{"v":1,"account_id":21,"access_token":"{secret}"}}"#).as_bytes(),
    );

    let loaded = store
        .load(21)
        .expect("defaults are accepted")
        .expect("credentials are present");
    assert_eq!(loaded.access_token(), secret);
    assert_eq!(loaded.refresh_token(), None);
    assert_eq!(loaded.expires_at(), None);
    assert_eq!(loaded.refresh_expires_at(), None);
}

#[test]
fn malformed_record_fields_are_reported_as_invalid_data() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let secret = test_access_token("missing-fields");
    store.backend().seed_raw(
        "22",
        format!(r#"{{"v":1,"account_id":22,"refresh_token":"{secret}"}}"#).as_bytes(),
    );

    let error = store.load(22).expect_err("missing access token must fail");
    assert_eq!(error, SecretStoreError::InvalidStoredData);
    assert_no_secret_in_error(&error, &secret);
}

#[test]
fn unsupported_schema_version_is_rejected() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    store
        .backend()
        .seed_raw("30", br#"{"v":2,"account_id":30,"access_token":"x"}"#);

    let error = store.load(30).expect_err("future version must fail");
    assert_eq!(error, SecretStoreError::UnsupportedVersion(2));
    assert!(error.to_string().contains('2'));
}

#[test]
fn account_mismatch_in_stored_record_is_rejected() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    let credentials = sample_credentials(42, "mismatch");
    store.store(&credentials).expect("store succeeds");
    let payload = store.backend().entries()[0].1.clone();
    store.backend().seed_raw("43", &payload);

    let error = store.load(43).expect_err("account mismatch must fail");
    assert_eq!(error, SecretStoreError::AccountMismatch);
}

#[test]
fn invalid_credentials_inside_stored_record_are_rejected() {
    let store = GitHubSecretStore::new(MockSecretBackend::new());
    store
        .backend()
        .seed_raw("44", br#"{"v":1,"account_id":44,"access_token":""}"#);

    let error = store.load(44).expect_err("empty stored token must fail");
    assert_eq!(error, SecretStoreError::InvalidStoredData);
}

#[test]
fn debug_redacts_access_and_refresh_tokens() {
    let credentials = sample_credentials(55, "debug-redaction");
    let access = credentials.access_token().to_owned();
    let refresh = credentials.refresh_token().unwrap().to_owned();

    let debug = format!("{credentials:?}");
    assert!(debug.contains("[REDACTED]"));
    assert!(!debug.contains(&access));
    assert!(!debug.contains(&refresh));
    assert!(debug.contains("account_id: 55"));
}

#[test]
fn error_messages_never_contain_secrets() {
    let secret = test_access_token("error-output");
    let credentials = sample_credentials(66, "error-output");
    let errors = [
        SecretStoreError::NotFound,
        SecretStoreError::Unavailable,
        SecretStoreError::AccessDenied,
        SecretStoreError::PlatformFailure,
        SecretStoreError::InvalidStoredData,
        SecretStoreError::UnsupportedVersion(9),
        SecretStoreError::AccountMismatch,
        SecretStoreError::InvalidCredentials("access token must not be empty"),
        SecretStoreError::SerializationFailure,
    ];
    for error in errors {
        assert_no_secret_in_error(&error, &secret);
        assert_no_secret_in_error(&error, credentials.access_token());
        assert_no_secret_in_error(&error, credentials.refresh_token().unwrap());
    }
}

#[test]
fn error_codes_are_stable() {
    assert_eq!(SecretStoreError::NotFound.code(), "secret_store_not_found");
    assert_eq!(
        SecretStoreError::Unavailable.code(),
        "secret_store_unavailable"
    );
    assert_eq!(
        SecretStoreError::AccessDenied.code(),
        "secret_store_access_denied"
    );
    assert_eq!(
        SecretStoreError::PlatformFailure.code(),
        "secret_store_platform_failure"
    );
    assert_eq!(
        SecretStoreError::InvalidStoredData.code(),
        "secret_store_invalid_data"
    );
    assert_eq!(
        SecretStoreError::UnsupportedVersion(3).code(),
        "secret_store_unsupported_version"
    );
    assert_eq!(
        SecretStoreError::AccountMismatch.code(),
        "secret_store_account_mismatch"
    );
    assert_eq!(
        SecretStoreError::InvalidCredentials("reason").code(),
        "secret_store_invalid_credentials"
    );
    assert_eq!(
        SecretStoreError::SerializationFailure.code(),
        "secret_store_serialization_failure"
    );
}

#[test]
fn keyring_error_mapping_covers_unavailable_and_missing_cases() {
    assert_eq!(
        map_keyring_error(keyring::Error::NoEntry),
        SecretStoreError::NotFound
    );
    assert_eq!(
        map_keyring_error(keyring::Error::BadEncoding(vec![0xff, 0xfe])),
        SecretStoreError::InvalidStoredData
    );
    assert_eq!(
        map_keyring_error(keyring::Error::Invalid(
            "service".to_owned(),
            "too long".to_owned()
        )),
        SecretStoreError::PlatformFailure
    );
}

#[test]
fn account_key_and_service_name_are_stable() {
    assert_eq!(account_key(42), "42");
    assert_eq!(KEYRING_SERVICE_NAME, "io.github.ikmiuq.githubdesktopwidget");
}

#[test]
fn native_store_constructs_without_accessing_os_keychain() {
    let _store = KeyringSecretStore::native();
    let _backend = KeyringBackend::new();
}

#[test]
fn keychain_unavailable_classification_covers_store_failures() {
    assert!(SecretStoreError::Unavailable.is_keychain_unavailable());
    assert!(SecretStoreError::AccessDenied.is_keychain_unavailable());
    assert!(SecretStoreError::PlatformFailure.is_keychain_unavailable());
    assert!(!SecretStoreError::NotFound.is_keychain_unavailable());
    assert!(!SecretStoreError::InvalidStoredData.is_keychain_unavailable());
    assert!(!SecretStoreError::AccountMismatch.is_keychain_unavailable());
    assert!(!SecretStoreError::SerializationFailure.is_keychain_unavailable());
}

#[test]
fn access_expiry_helper_uses_unix_timestamps() {
    let credentials = sample_credentials(88, "expiry");
    assert!(!credentials.is_access_expired_at(1_899_999_999));
    assert!(credentials.is_access_expired_at(1_900_000_000));
    assert!(credentials.is_access_expired_at(1_900_000_001));

    let without_expiry =
        GitHubCredentials::new(89, test_access_token("no-expiry"), None, None, None).unwrap();
    assert!(!without_expiry.is_access_expired_at(u64::MAX));
}

fn assert_no_secret_in_error(error: &SecretStoreError, secret: &str) {
    let display = error.to_string();
    let debug = format!("{error:?}");
    assert!(!display.contains(secret), "Display leaked a secret");
    assert!(!debug.contains(secret), "Debug leaked a secret");
}

fn contains_bytes(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty()
        && haystack
            .windows(needle.len())
            .any(|window| window == needle)
}

mod common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use common::*;
use github_api_client::{
    ClientConfig, ClientDependencies, FakeTime, FixedJitter, GitHubClient, JitterSource,
    ReqwestTransport, RetryPolicy, StaticTokenProvider, TimeSource,
};
use sync_scheduler::{
    GitHubSyncConfig, GitHubSyncExecutor, RunStatus, SchedulerDependencies, SyncCategory,
    SyncInterval, SyncScheduler, SyncSettings,
};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TOKEN: &str = "test-access-token";

#[tokio::test]
async fn real_http_transport_etag_304_and_headers_via_local_mock_server() {
    let server = MockServer::start().await;
    let events_body = serde_json::to_string(&sample_events_json()).unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hits_for_responder = Arc::clone(&hits);
    let body_for_responder = events_body.clone();
    Mock::given(method("GET"))
        .and(path("/users/octocat/events"))
        .respond_with(move |_request: &wiremock::Request| {
            if hits_for_responder.fetch_add(1, Ordering::SeqCst) == 0 {
                ResponseTemplate::new(200)
                    .insert_header("etag", "\"ev-http-1\"")
                    .insert_header("x-poll-interval", "60")
                    .insert_header("x-ratelimit-resource", "core")
                    .insert_header("x-ratelimit-remaining", "4999")
                    .set_body_string(body_for_responder.clone())
            } else {
                ResponseTemplate::new(304)
                    .insert_header("etag", "\"ev-http-1\"")
                    .insert_header("x-poll-interval", "60")
                    .insert_header("x-ratelimit-resource", "core")
                    .insert_header("x-ratelimit-remaining", "4999")
            }
        })
        .expect(2)
        .mount(&server)
        .await;

    let retry = RetryPolicy {
        max_retries: 0,
        base_delay: Duration::from_secs(1),
        max_delay: Duration::from_secs(60),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(120),
    };
    let time = FakeTime::epoch(1_700_000_000);
    let dependencies = ClientDependencies::new(
        Arc::new(ReqwestTransport::new().unwrap()),
        Arc::new(StaticTokenProvider::bearer(TOKEN).with_namespace("account-42")),
    )
    .with_time_source(Arc::new(time.clone()))
    .with_jitter(Arc::new(FixedJitter(0.0)));
    let config = ClientConfig::new()
        .with_api_base_url_str(&server.uri())
        .unwrap()
        .with_user_agent("github-desktop-widget-sync-tests/0.1")
        .with_retry_policy(retry.clone());
    let client = GitHubClient::from_parts(config, dependencies);
    let cache = RecordingCache::new();
    let executor = Arc::new(GitHubSyncExecutor::new(
        client,
        GitHubSyncConfig::new("octocat"),
    ));
    let jitter: Arc<dyn JitterSource> = Arc::new(FixedJitter(0.0));
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        SchedulerDependencies::new(
            executor,
            Arc::clone(&cache) as _,
            Arc::new(time.clone()) as Arc<dyn TimeSource>,
        )
        .with_jitter(jitter)
        .with_retry_policy(retry),
    );

    let first = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        first.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(cache.commit_count(), 1);

    time.advance(Duration::from_secs(60));
    let second = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(second.outcomes[0].status, RunStatus::NotModified);
    assert_eq!(cache.commit_count(), 2);
    assert!(cache.commits()[1].data.is_none());
    assert!(cache.cached(SyncCategory::Events).is_some());

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.method.as_str(), "GET");
        assert_eq!(request.url.path(), "/users/octocat/events");
        assert_eq!(
            request
                .headers
                .get("authorization")
                .unwrap()
                .to_str()
                .unwrap(),
            format!("Bearer {TOKEN}")
        );
        assert_eq!(
            request.headers.get("accept").unwrap().to_str().unwrap(),
            "application/vnd.github+json"
        );
        assert_eq!(
            request
                .headers
                .get("x-github-api-version")
                .unwrap()
                .to_str()
                .unwrap(),
            "2026-03-10"
        );
        assert!(request
            .headers
            .get("user-agent")
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("github-desktop-widget-sync-tests/"));
    }
    assert!(requests[0].headers.get("if-none-match").is_none());
    assert_eq!(
        requests[1]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"ev-http-1\""
    );
}

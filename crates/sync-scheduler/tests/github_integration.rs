mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use github_api_client::{
    ClientConfig, ClientDependencies, FakeTime, FixedJitter, GitHubClient, JitterSource,
    MockTransport, RetryPolicy, StaticTokenProvider, TimeSource,
};
use sync_scheduler::{
    GitHubSyncConfig, GitHubSyncExecutor, RunStatus, SchedulerDependencies, SyncCategory, SyncData,
    SyncErrorKind, SyncInterval, SyncScheduler, SyncSettings,
};

const TOKEN: &str = "test-access-token";

fn retry_policy(max_retries: u32, base_delay_secs: u64) -> RetryPolicy {
    RetryPolicy {
        max_retries,
        base_delay: Duration::from_secs(base_delay_secs),
        max_delay: Duration::from_secs(60),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(120),
    }
}

fn test_client(transport: MockTransport, time: FakeTime, retry: RetryPolicy) -> GitHubClient {
    let dependencies = ClientDependencies::new(
        Arc::new(transport),
        Arc::new(StaticTokenProvider::bearer(TOKEN).with_namespace("account-42")),
    )
    .with_time_source(Arc::new(time))
    .with_jitter(Arc::new(FixedJitter(0.0)));
    let config = ClientConfig::new()
        .with_api_base_url_str("https://api.github.com")
        .unwrap()
        .with_user_agent("github-desktop-widget-sync-tests/0.1")
        .with_retry_policy(retry);
    GitHubClient::from_parts(config, dependencies)
}

fn scheduler_with_client(
    client: GitHubClient,
    config: GitHubSyncConfig,
    time: FakeTime,
    cache: Arc<RecordingCache>,
    retry: RetryPolicy,
    interval: SyncInterval,
) -> SyncScheduler {
    let executor = Arc::new(GitHubSyncExecutor::new(client, config));
    let jitter: Arc<dyn JitterSource> = Arc::new(FixedJitter(0.0));
    let dependencies =
        SchedulerDependencies::new(executor, cache, Arc::new(time) as Arc<dyn TimeSource>)
            .with_jitter(jitter)
            .with_retry_policy(retry);
    SyncScheduler::new(SyncSettings::new(42).with_interval(interval), dependencies)
}

fn events_headers(
    etag: &'static str,
    poll_interval: &'static str,
) -> Vec<(&'static str, &'static str)> {
    vec![
        ("etag", etag),
        ("x-poll-interval", poll_interval),
        ("x-ratelimit-resource", "core"),
        ("x-ratelimit-limit", "5000"),
        ("x-ratelimit-remaining", "4999"),
        ("x-ratelimit-reset", "1700003600"),
    ]
}

#[tokio::test]
async fn events_etag_304_poll_interval_and_atomic_metadata_update() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat"),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );

    let events_body = serde_json::to_string(&sample_events_json()).unwrap();
    transport.push_response(200, &events_headers("\"ev-1\"", "120"), &events_body);
    let first = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        first.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(cache.commit_count(), 1);
    let first_commit = &cache.commits()[0];
    assert_eq!(first_commit.category, SyncCategory::Events);
    assert_eq!(first_commit.etag.as_deref(), Some("\"ev-1\""));
    assert_eq!(first_commit.poll_interval, Some(Duration::from_secs(120)));
    assert!(matches!(
        first_commit.data,
        Some(SyncData::Events { ref events }) if events.len() == 1
    ));
    assert_eq!(cache.failure_count(), 0);
    assert_eq!(scheduler.status().last_error, None);
    assert_eq!(scheduler.status().last_success_at, Some(start));

    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method.as_str(), "GET");
    assert_eq!(request.url.path(), "/users/octocat/events");
    assert!(request
        .url
        .query()
        .is_some_and(|query| query.contains("per_page=100")));
    assert_eq!(
        request
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("Bearer {TOKEN}")
    );
    assert!(request.headers.get("if-none-match").is_none());
    assert!(!request.url.as_str().contains(TOKEN));

    // X-Poll-Interval (120s) has priority over manual refresh and base cadence.
    time.advance(Duration::from_secs(60));
    let throttled = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(
        throttled.outcomes[0].status,
        RunStatus::Skipped {
            reason: sync_scheduler::SkipReason::PollInterval,
            next_attempt_at: Some(start + Duration::from_secs(120)),
        }
    );
    assert_eq!(transport.request_count(), 1);
    assert_eq!(cache.commit_count(), 1);

    // After the poll floor, the client sends If-None-Match and handles 304.
    time.advance(Duration::from_secs(60));
    transport.push_response(304, &events_headers("\"ev-1\"", "120"), "");
    let second = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(second.outcomes[0].status, RunStatus::NotModified);
    assert_eq!(cache.commit_count(), 2);
    let second_commit = &cache.commits()[1];
    assert!(second_commit.data.is_none());
    assert_eq!(second_commit.items, 0);
    assert!(cache.cached(SyncCategory::Events).is_some());
    assert_eq!(
        scheduler.status().last_success_at,
        Some(start + Duration::from_secs(120))
    );
    assert_eq!(scheduler.status().last_error, None);

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].method.as_str(), "GET");
    assert_eq!(
        requests[1]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"ev-1\""
    );
    for request in &requests {
        assert_eq!(request.method.as_str(), "GET");
        assert!(!request.url.as_str().contains("/notifications"));
        assert!(!request.url.as_str().contains("/search"));
        assert!(!request.url.as_str().contains(TOKEN));
    }

    let dto_json = serde_json::to_string(&scheduler.status().to_dto()).unwrap();
    assert!(!dto_json.contains(TOKEN));
}

#[tokio::test]
async fn cache_commit_failure_defers_etag_persistence_until_commit_succeeds() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat"),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );

    let events_v1 = serde_json::to_string(&sample_events_json()).unwrap();
    transport.push_response(200, &events_headers("\"ev-1\"", "60"), &events_v1);
    let first = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        first.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(cache.commit_count(), 1);

    // A 200 with a new ETag whose cache commit fails must not persist the new
    // validator, otherwise the next conditional request could return 304 and
    // hide the uncommitted payload behind the old cached body.
    time.advance(Duration::from_secs(60));
    let mut events_v2_json = sample_events_json();
    if let Some(events) = events_v2_json.as_array_mut() {
        let mut second = events[0].clone();
        second["id"] = serde_json::json!("evt-2");
        events.push(second);
    }
    let events_v2 = serde_json::to_string(&events_v2_json).unwrap();
    transport.push_response(200, &events_headers("\"ev-2\"", "60"), &events_v2);
    cache.fail_next_commit();
    let failed = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(failed.outcomes[0].status, RunStatus::Failed);
    assert_eq!(
        failed.outcomes[0].error.as_ref().unwrap().kind,
        SyncErrorKind::Cache
    );
    assert_eq!(cache.commit_count(), 1);
    assert!(matches!(
        cache.cached(SyncCategory::Events),
        Some(SyncData::Events { ref events }) if events.len() == 1
    ));

    // The retry rolls back to the previously committed ETag ("ev-1"), not the
    // failed "ev-2", and successfully commits the full 200 payload.
    time.advance(Duration::from_secs(60));
    transport.push_response(200, &events_headers("\"ev-2\"", "60"), &events_v2);
    let recovered = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        recovered.outcomes[0].status,
        RunStatus::Modified { items: 2 }
    ));
    assert_eq!(cache.commit_count(), 2);
    assert!(matches!(
        cache.cached(SyncCategory::Events),
        Some(SyncData::Events { ref events }) if events.len() == 2
    ));
    let requests = transport.requests();
    assert_eq!(requests.len(), 3);
    assert_eq!(
        requests[2]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"ev-1\""
    );

    // Only after the successful cache commit does the new validator become
    // active for the next conditional request.
    time.advance(Duration::from_secs(60));
    transport.push_response(304, &events_headers("\"ev-2\"", "60"), "");
    let not_modified = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(not_modified.outcomes[0].status, RunStatus::NotModified);
    let requests = transport.requests();
    assert_eq!(
        requests[3]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"ev-2\""
    );

    // When there is no previously committed ETag, a failed first commit must
    // leave the validator absent so the next request is unconditional.
    let issues = serde_json::to_string(&sample_issues_json()).unwrap();
    transport.push_response(200, &[("etag", "\"issues-1\"")], &issues);
    cache.fail_next_commit();
    let failed_tasks = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(failed_tasks.outcomes[0].status, RunStatus::Failed);
    transport.push_response(200, &[("etag", "\"issues-1\"")], &issues);
    let recovered_tasks = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert!(matches!(
        recovered_tasks.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    let requests = transport.requests();
    assert_eq!(requests.len(), 6);
    assert!(requests[5].headers.get("if-none-match").is_none());
}

#[tokio::test]
async fn retry_after_429_pauses_all_requests_until_retry_at() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat"),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );
    transport.push_response(
        429,
        &[
            ("retry-after", "120"),
            ("x-ratelimit-resource", "core"),
            ("x-ratelimit-limit", "5000"),
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1700000120"),
        ],
        r#"{"message":"secondary rate limit"}"#,
    );

    let failed = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    let until = start + Duration::from_secs(120);
    assert_eq!(
        failed.outcomes[0].status,
        RunStatus::RateLimited {
            retry_at: Some(until)
        }
    );
    let error = failed.outcomes[0].error.as_ref().unwrap();
    assert_eq!(error.kind, SyncErrorKind::RateLimited);
    assert_eq!(error.retry_at, Some(until));
    assert_eq!(error.retry_after_ms, Some(120_000));
    assert_eq!(cache.commit_count(), 0);
    assert_eq!(cache.failure_count(), 1);
    assert_eq!(scheduler.status().paused_until, Some(until));
    assert_eq!(transport.request_count(), 1);

    // Manual refresh while paused returns immediately without sending a request.
    let blocked = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(
        blocked.outcomes[0].status,
        RunStatus::RateLimited {
            retry_at: Some(until)
        }
    );
    assert_eq!(transport.request_count(), 1);

    time.advance(Duration::from_secs(119));
    let still_blocked = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(
        still_blocked.outcomes[0].status,
        RunStatus::RateLimited {
            retry_at: Some(until)
        }
    );
    assert_eq!(transport.request_count(), 1);

    time.advance(Duration::from_secs(1));
    let events_body = serde_json::to_string(&sample_events_json()).unwrap();
    transport.push_response(200, &events_headers("\"ev-2\"", "60"), &events_body);
    let resumed = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        resumed.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(transport.request_count(), 2);
    assert_eq!(cache.commit_count(), 1);
    let status = scheduler.status();
    assert_eq!(status.paused_until, None);
    assert_eq!(status.last_error, None);
    assert_eq!(status.last_success_at, Some(until));
}

#[tokio::test]
async fn client_retries_transient_5xx_with_backoff_and_commits_once() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(1, 2);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat"),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );
    transport.push_response(503, &[], r#"{"message":"unavailable"}"#);
    let events_body = serde_json::to_string(&sample_events_json()).unwrap();
    transport.push_response(200, &events_headers("\"ev-1\"", "60"), &events_body);

    let outcome = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        outcome.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(transport.request_count(), 2);
    assert_eq!(cache.commit_count(), 1);
    assert_eq!(cache.failure_count(), 0);
    assert_eq!(scheduler.status().last_error, None);
    assert_eq!(
        scheduler.status().last_success_at,
        Some(start + Duration::from_secs(2))
    );
    assert_eq!(time.current(), start + Duration::from_secs(2));
}

#[tokio::test]
async fn graphql_partial_is_not_success_and_complete_commits_once() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat"),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );

    let partial = serde_json::to_string(&contributions_partial_json()).unwrap();
    transport.push_response(200, &[("content-type", "application/json")], &partial);
    let failed = scheduler
        .request_manual(Some(&[SyncCategory::Contributions]))
        .await;
    assert_eq!(failed.outcomes[0].status, RunStatus::Failed);
    let error = failed.outcomes[0].error.as_ref().unwrap();
    assert_eq!(error.kind, SyncErrorKind::GraphQl);
    assert!(!error.retryable);
    assert_eq!(cache.commit_count(), 0);
    assert_eq!(cache.failure_count(), 1);
    assert_eq!(
        scheduler.status().last_error.as_ref().unwrap().kind,
        SyncErrorKind::GraphQl
    );

    let complete = serde_json::to_string(&contributions_json()).unwrap();
    transport.push_response(200, &[("content-type", "application/json")], &complete);
    let success = scheduler
        .request_manual(Some(&[SyncCategory::Contributions]))
        .await;
    assert!(matches!(
        success.outcomes[0].status,
        RunStatus::Modified { items: 5 }
    ));
    assert_eq!(cache.commit_count(), 1);
    let commit = &cache.commits()[0];
    assert_eq!(commit.category, SyncCategory::Contributions);
    assert_eq!(commit.etag, None);
    assert_eq!(commit.poll_interval, None);
    assert!(matches!(commit.data, Some(SyncData::Contributions { .. })));
    assert_eq!(scheduler.status().last_error, None);

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    for request in &requests {
        assert_eq!(request.method.as_str(), "POST");
        assert_eq!(request.url.path(), "/graphql");
        assert_eq!(
            request
                .headers
                .get("content-type")
                .unwrap()
                .to_str()
                .unwrap(),
            "application/json"
        );
        assert!(request.headers.get("if-none-match").is_none());
        let body = String::from_utf8_lossy(request.body.as_deref().unwrap_or_default());
        assert!(body.contains("\"query\""));
        assert!(!body.contains("mutation"));
        assert!(!body.contains("subscription"));
    }
}

#[tokio::test]
async fn repositories_combine_profile_and_repo_page_in_one_atomic_commit() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat"),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );

    let user = serde_json::to_string(&sample_user_json()).unwrap();
    let repos = serde_json::to_string(&sample_repos_json()).unwrap();
    transport.push_response(200, &[("etag", "\"u-1\"")], &user);
    transport.push_response(200, &[("etag", "\"r-1\"")], &repos);
    let first = scheduler
        .request_manual(Some(&[SyncCategory::Repositories]))
        .await;
    assert!(matches!(
        first.outcomes[0].status,
        RunStatus::Modified { items: 2 }
    ));
    assert_eq!(
        cache.commit_count(),
        1,
        "profile+repos commit atomically once"
    );
    assert!(matches!(
        cache.commits()[0].data,
        Some(SyncData::Repositories {
            profile: Some(_),
            repositories: Some(ref repositories),
        }) if repositories.len() == 1
    ));
    assert_eq!(cache.failures().len(), 0);

    transport.push_response(304, &[("etag", "\"u-1\"")], "");
    transport.push_response(200, &[("etag", "\"r-2\"")], &repos);
    let second = scheduler
        .request_manual(Some(&[SyncCategory::Repositories]))
        .await;
    assert!(matches!(
        second.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(cache.commit_count(), 2);
    assert!(matches!(
        cache.commits()[1].data,
        Some(SyncData::Repositories {
            profile: None,
            repositories: Some(ref repositories),
        }) if repositories.len() == 1
    ));
    let requests = transport.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[0].url.path(), "/user");
    assert_eq!(requests[1].url.path(), "/user/repos");
    assert_eq!(
        requests[2]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"u-1\""
    );
    assert_eq!(
        requests[3]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"r-1\""
    );
    for request in &requests {
        assert_eq!(request.method.as_str(), "GET");
        assert!(!request.url.as_str().contains(TOKEN));
    }
}

#[tokio::test]
async fn tasks_and_projects_use_read_only_endpoints() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat").with_organizations(vec!["octo".to_string()]),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );
    let issues = serde_json::to_string(&sample_issues_json()).unwrap();
    let projects = serde_json::to_string(&sample_projects_json()).unwrap();
    transport.push_response(200, &[("etag", "\"issues-1\"")], &issues);
    transport.push_response(200, &[("etag", "\"projects-1\"")], &projects);

    let tasks = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert!(matches!(
        tasks.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    let projects_outcome = scheduler
        .request_manual(Some(&[SyncCategory::Projects]))
        .await;
    assert!(matches!(
        projects_outcome.outcomes[0].status,
        RunStatus::Modified { items: 1 }
    ));
    assert_eq!(cache.commit_count(), 2);

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].url.path(), "/issues");
    let query = requests[0].url.query().unwrap();
    assert!(query.contains("filter=all"));
    assert!(query.contains("state=open"));
    assert_eq!(requests[1].url.path(), "/orgs/octo/projectsV2");
    for request in &requests {
        assert_eq!(request.method.as_str(), "GET");
        assert!(!request.url.as_str().contains("/search"));
        assert!(!request.url.as_str().contains("/notifications"));
        assert!(!request.url.as_str().contains(TOKEN));
    }
}

#[tokio::test]
async fn mixed_projects_200_and_304_preserves_unchanged_organization_projects() {
    let start = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let time = FakeTime::new(start);
    let transport = MockTransport::new();
    let retry = retry_policy(0, 1);
    let client = test_client(transport.clone(), time.clone(), retry.clone());
    let cache = RecordingCache::new();
    let scheduler = scheduler_with_client(
        client,
        GitHubSyncConfig::new("octocat")
            .with_organizations(vec!["alpha".to_string(), "beta".to_string()]),
        time.clone(),
        Arc::clone(&cache),
        retry,
        SyncInterval::Manual,
    );

    let alpha_v1 = serde_json::to_string(&serde_json::json!([{
        "id": 1,
        "number": 1,
        "title": "Alpha roadmap",
        "state": "open"
    }]))
    .unwrap();
    let beta_v1 = serde_json::to_string(&serde_json::json!([{
        "id": 2,
        "number": 2,
        "title": "Beta roadmap",
        "state": "open"
    }]))
    .unwrap();
    transport.push_response(200, &[("etag", "\"alpha-1\"")], &alpha_v1);
    transport.push_response(200, &[("etag", "\"beta-1\"")], &beta_v1);
    let first = scheduler
        .request_manual(Some(&[SyncCategory::Projects]))
        .await;
    assert!(matches!(
        first.outcomes[0].status,
        RunStatus::Modified { items: 2 }
    ));
    assert_eq!(cache.commit_count(), 1);
    assert!(matches!(
        cache.cached(SyncCategory::Projects),
        Some(SyncData::Projects { ref projects })
            if projects.len() == 2
                && projects.iter().any(|project| project.title == "Alpha roadmap")
                && projects.iter().any(|project| project.title == "Beta roadmap")
    ));

    let alpha_v2 = serde_json::to_string(&serde_json::json!([{
        "id": 10,
        "number": 10,
        "title": "Alpha roadmap updated",
        "state": "open"
    }]))
    .unwrap();
    transport.push_response(200, &[("etag", "\"alpha-2\"")], &alpha_v2);
    transport.push_response(304, &[("etag", "\"beta-1\"")], "");
    let mixed = scheduler
        .request_manual(Some(&[SyncCategory::Projects]))
        .await;
    assert!(matches!(
        mixed.outcomes[0].status,
        RunStatus::Modified { items: 2 }
    ));
    assert_eq!(cache.commit_count(), 2);
    let commit = &cache.commits()[1];
    match commit.data.as_ref() {
        Some(SyncData::Projects { projects }) => {
            assert_eq!(projects.len(), 2);
            assert!(projects
                .iter()
                .any(|project| project.title == "Alpha roadmap updated"));
            assert!(projects
                .iter()
                .any(|project| project.title == "Beta roadmap"));
        }
        other => panic!("expected full Projects snapshot, got {other:?}"),
    }
    let requests = transport.requests();
    assert_eq!(requests.len(), 4);
    assert_eq!(requests[2].url.path(), "/orgs/alpha/projectsV2");
    assert_eq!(requests[3].url.path(), "/orgs/beta/projectsV2");
    assert_eq!(
        requests[2]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"alpha-1\""
    );
    assert_eq!(
        requests[3]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"beta-1\""
    );
}

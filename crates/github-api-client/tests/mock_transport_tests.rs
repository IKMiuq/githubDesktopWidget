use std::sync::Arc;
use std::time::{Duration, SystemTime};

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use github_api_client::*;

const TOKEN: &str = "test-access-token";

fn base_config(retry: RetryPolicy) -> ClientConfig {
    ClientConfig::new()
        .with_api_base_url_str("https://api.github.com")
        .unwrap()
        .with_user_agent("github-desktop-widget-tests/0.1")
        .with_retry_policy(retry)
}

fn retry(max_retries: u32) -> RetryPolicy {
    RetryPolicy {
        max_retries,
        base_delay: Duration::from_millis(100),
        max_delay: Duration::from_secs(1),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(120),
    }
}

fn test_client(
    transport: MockTransport,
    time: FakeTime,
    retry_policy: RetryPolicy,
) -> GitHubClient {
    let deps = ClientDependencies::new(
        Arc::new(transport),
        Arc::new(StaticTokenProvider::bearer(TOKEN).with_namespace("user-42")),
    )
    .with_time_source(Arc::new(time))
    .with_jitter(Arc::new(FixedJitter(0.5)));
    GitHubClient::from_parts(base_config(retry_policy), deps)
}

fn setup(retry_policy: RetryPolicy) -> (GitHubClient, MockTransport, FakeTime) {
    let transport = MockTransport::new();
    let time = FakeTime::epoch(1_700_000_000);
    let client = test_client(transport.clone(), time.clone(), retry_policy);
    (client, transport, time)
}

fn user_json(login: &str) -> Value {
    json!({
        "login": login,
        "id": 42,
        "node_id": "MDQ6VXNlcjQy",
        "avatar_url": "https://avatars.example.test/u/42",
        "html_url": format!("https://github.com/{login}"),
        "name": "Test User",
        "public_repos": 3,
        "total_private_repos": 2,
        "type": "User"
    })
}

fn user_headers() -> Vec<(&'static str, &'static str)> {
    vec![
        ("etag", "\"user-etag-1\""),
        ("last-modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
        ("x-poll-interval", "60"),
        ("x-ratelimit-resource", "core"),
        ("x-ratelimit-limit", "5000"),
        ("x-ratelimit-remaining", "4999"),
        ("x-ratelimit-reset", "1700003600"),
    ]
}

#[tokio::test]
async fn request_headers_auth_version_and_redacted_debug() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(200, &user_headers(), &user_json("octocat"));

    let outcome = client.get_authenticated_user().await.unwrap();
    let data = match outcome {
        FetchOutcome::Modified { data, meta } => {
            assert_eq!(meta.status, 200);
            assert_eq!(meta.etag.as_deref(), Some("\"user-etag-1\""));
            assert_eq!(meta.poll_interval, Some(Duration::from_secs(60)));
            assert_eq!(meta.rate_limit.as_ref().unwrap().remaining, Some(4999));
            assert_eq!(meta.api_version_selected, None);
            data
        }
        FetchOutcome::NotModified { .. } => panic!("expected modified response"),
    };
    assert_eq!(data.login, "octocat");
    assert_eq!(data.id, 42);
    assert_eq!(data.total_private_repos, Some(2));

    let requests = transport.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(request.url.as_str(), "https://api.github.com/user");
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
    assert!(!request
        .headers
        .get("user-agent")
        .unwrap()
        .to_str()
        .unwrap()
        .is_empty());
    assert!(!request.headers.contains_key("if-none-match"));

    let debug_request = format!("{request:?}");
    assert!(
        !debug_request.contains(TOKEN),
        "token leaked in request Debug: {debug_request}"
    );
    assert!(debug_request.contains("[REDACTED]"));
    let secret = SecretString::new(TOKEN);
    assert!(!format!("{secret:?}").contains(TOKEN));
    assert!(!format!("{secret}").contains(TOKEN));
    assert!(!format!("{client:?}").contains(TOKEN));
}

#[tokio::test]
async fn etag_conditional_304_preserves_data_and_sends_validators() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(200, &user_headers(), &user_json("octocat"));
    transport.push_response(
        304,
        &[("etag", "\"user-etag-1\""), ("x-poll-interval", "90")],
        "",
    );

    let first = client.get_user("octocat").await.unwrap();
    assert!(!first.is_not_modified());
    assert_eq!(first.meta().etag.as_deref(), Some("\"user-etag-1\""));

    let second = client.get_user("octocat").await.unwrap();
    assert!(second.is_not_modified());
    assert!(second.clone().into_data().is_none());
    assert_eq!(second.meta().status, 304);
    assert_eq!(second.meta().etag.as_deref(), Some("\"user-etag-1\""));
    assert_eq!(
        second.meta().last_modified.as_deref(),
        Some("Wed, 21 Oct 2015 07:28:00 GMT")
    );
    assert_eq!(second.meta().poll_interval, Some(Duration::from_secs(90)));

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    let conditional = &requests[1];
    assert_eq!(
        conditional
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"user-etag-1\""
    );
    assert_eq!(
        conditional
            .headers
            .get("if-modified-since")
            .unwrap()
            .to_str()
            .unwrap(),
        "Wed, 21 Oct 2015 07:28:00 GMT"
    );
    assert!(transport.queued() == 0);
}

#[tokio::test]
async fn etag_cache_is_removed_on_404_and_scoped_by_auth_namespace() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(200, &[("etag", "\"v1\"")], &user_json("octocat"));
    transport.push_json(404, &[], &json!({"message":"Not Found"}));
    transport.push_json(200, &[("etag", "\"v2\"")], &user_json("octocat"));

    let _ = client.get_user("octocat").await.unwrap();
    let err = client.get_user("octocat").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::NotFound);
    let _ = client.get_user("octocat").await.unwrap();

    let requests = transport.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].headers.contains_key("if-none-match"));
    // 404 removed the validator, so the retry after 404 starts fresh.
    assert!(!requests[2].headers.contains_key("if-none-match"));

    let key_a = cache_key("https://api.github.com/user", "user-42", true);
    let key_b = cache_key("https://api.github.com/user", "user-43", true);
    let key_c = cache_key("https://api.github.com/user", "user-42", false);
    assert_ne!(key_a, key_b);
    assert_ne!(key_a, key_c);
}

fn issues_page_link(base: &str, _page: u32, next_page: Option<u32>) -> String {
    let mut values = Vec::new();
    if let Some(next) = next_page {
        values.push(format!(
            "<{base}/repos/octo/hello/issues?page={next}&per_page=1>; rel=\"next\""
        ));
        values.push(format!(
            "<{base}/repos/octo/hello/issues?page=3&per_page=1>; rel=\"last\""
        ));
    }
    values.join(", ")
}

#[tokio::test]
async fn pagination_follows_link_header_and_collects_pages() {
    let (client, transport, _time) = setup(retry(0));
    let page1_link = issues_page_link("https://api.github.com", 1, Some(2));
    let page2_link = issues_page_link("https://api.github.com", 2, None);
    transport.push_response(
        200,
        &[("link", &page1_link), ("etag", "\"issues-p1\"")],
        &json!([{"id": 1, "number": 1, "title": "one", "state": "open"}]).to_string(),
    );
    transport.push_response(
        200,
        &[("link", &page2_link), ("etag", "\"issues-p2\"")],
        &json!([{"id": 2, "number": 2, "title": "two", "state": "open"}]).to_string(),
    );

    let params = IssueListParams {
        per_page: Some(1),
        ..Default::default()
    };
    let mut paginator = client.paginate_repo_issues("octo", "hello", &params);
    let pages = paginator.collect_all().await.unwrap();
    assert_eq!(pages.len(), 2);
    let mut titles = Vec::new();
    for page in &pages {
        match page {
            FetchOutcome::Modified { data, .. } => {
                titles.extend(data.iter().map(|issue| issue.title.clone()));
            }
            FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
        }
    }
    assert_eq!(titles, vec!["one", "two"]);
    assert_eq!(paginator.pages_fetched(), 2);
    assert_eq!(paginator.items_fetched(), 2);
    assert!(!paginator.is_truncated());

    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[0].url.as_str(),
        "https://api.github.com/repos/octo/hello/issues?per_page=1"
    );
    // Second request follows the exact Link URL (no hand-built page URL).
    assert_eq!(
        requests[1].url.as_str(),
        "https://api.github.com/repos/octo/hello/issues?page=2&per_page=1"
    );
}

#[tokio::test]
async fn pagination_304_reuses_cached_link_header_and_cursor_urls() {
    let (client, transport, _time) = setup(retry(0));
    let page1 =
        "<https://api.github.com/orgs/acme/projectsV2?after=cursor%2B1&per_page=1>; rel=\"next\"";
    // First request (200) caches validators + next link.
    transport.push_response(
        200,
        &[("link", page1), ("etag", "\"projects-p1\"")],
        &json!([{"id": 1, "number": 1, "title": "P1"}]).to_string(),
    );
    // Second request (304) omits Link; cached Link must still advance pagination.
    transport.push_response(304, &[("etag", "\"projects-p1\"")], "");
    transport.push_response(
        200,
        &[("etag", "\"projects-p2\"")],
        &json!([{"id": 2, "number": 2, "title": "P2"}]).to_string(),
    );

    let params = ProjectListParams {
        per_page: Some(1),
        ..Default::default()
    };
    let mut first_paginator = client.paginate_org_projects_v2("acme", &params);
    let first_page = first_paginator.next_page().await.unwrap().unwrap();
    assert!(!first_page.is_not_modified());
    assert_eq!(
        first_paginator.next_url().unwrap().as_str(),
        "https://api.github.com/orgs/acme/projectsV2?after=cursor%2B1&per_page=1"
    );

    let mut second_paginator = client.paginate_org_projects_v2("acme", &params);
    let cached = second_paginator.next_page().await.unwrap().unwrap();
    assert!(cached.is_not_modified());
    assert_eq!(
        second_paginator.next_url().unwrap().as_str(),
        "https://api.github.com/orgs/acme/projectsV2?after=cursor%2B1&per_page=1"
    );
    let second_page = second_paginator.next_page().await.unwrap().unwrap();
    assert!(!second_page.is_not_modified());
    match second_page {
        FetchOutcome::Modified { data, .. } => assert_eq!(data[0].title, "P2"),
        FetchOutcome::NotModified { .. } => panic!("expected modified page 2"),
    }

    let requests = transport.requests();
    assert_eq!(requests.len(), 3);
    assert!(requests[1].headers.contains_key("if-none-match"));
    assert_eq!(
        requests[2].url.as_str(),
        "https://api.github.com/orgs/acme/projectsV2?after=cursor%2B1&per_page=1"
    );
}

#[tokio::test]
async fn pagination_recovers_after_transient_page_error() {
    let (client, transport, _time) = setup(retry(0));
    let page1_link = issues_page_link("https://api.github.com", 1, Some(2));
    transport.push_error(TransportError::Network {
        message: "temporary reset".to_string(),
    });
    transport.push_response(
        200,
        &[("link", &page1_link), ("etag", "\"issues-p1\"")],
        &json!([{"id": 1, "number": 1, "title": "one", "state": "open"}]).to_string(),
    );
    transport.push_response(
        200,
        &[("etag", "\"issues-p2\"")],
        &json!([{"id": 2, "number": 2, "title": "two", "state": "open"}]).to_string(),
    );

    let params = IssueListParams {
        per_page: Some(1),
        ..Default::default()
    };
    let mut paginator = client.paginate_repo_issues("octo", "hello", &params);
    let err = paginator.next_page().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    assert_eq!(transport.request_count(), 1);
    assert_eq!(paginator.pages_fetched(), 0);
    assert!(paginator.next_url().is_some());

    // Retrying after the failed request must request the same page again.
    let page = paginator
        .next_page()
        .await
        .unwrap()
        .expect("first page after retry");
    match page {
        FetchOutcome::Modified { data, .. } => assert_eq!(data[0].title, "one"),
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }
    assert_eq!(transport.request_count(), 2);
    assert_eq!(
        transport.requests()[1].url.as_str(),
        "https://api.github.com/repos/octo/hello/issues?per_page=1"
    );
    assert_eq!(paginator.pages_fetched(), 1);

    let page = paginator.next_page().await.unwrap().expect("second page");
    match page {
        FetchOutcome::Modified { data, .. } => assert_eq!(data[0].title, "two"),
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }
    assert_eq!(transport.request_count(), 3);
    assert_eq!(
        transport.requests()[2].url.as_str(),
        "https://api.github.com/repos/octo/hello/issues?page=2&per_page=1"
    );
    assert!(paginator.next_page().await.unwrap().is_none());
}

#[tokio::test]
async fn pagination_rejects_cycles_and_off_origin_links_without_sending() {
    let (client, transport, _time) = setup(retry(0));
    // Self-cycle: Link next == current page.
    transport.push_response(
        200,
        &[(
            "link",
            "<https://api.github.com/users/octocat/events?page=1>; rel=\"next\"",
        )],
        "[]",
    );
    let first_page_params = PageParams {
        page: Some(1),
        ..Default::default()
    };
    let mut paginator = client.paginate_user_events("octocat", &first_page_params);
    let err = paginator.next_page().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidResponse);
    assert!(err.to_string().contains("cycle"));
    assert_eq!(transport.request_count(), 1);

    // Off-origin Link must be rejected before a request is sent there.
    transport.clear();
    transport.push_response(
        200,
        &[("link", "<https://evil.example/steal>; rel=\"next\"")],
        "[]",
    );
    let mut paginator = client.paginate_user_events("octocat", &PageParams::default());
    let err = paginator.next_page().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidResponse);
    assert!(err.to_string().contains("different origin"));
    assert!(!err.to_string().contains(TOKEN));
    assert_eq!(transport.request_count(), 1);
}

#[tokio::test]
async fn pagination_caps_pages_and_marks_truncated() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_response(
        200,
        &[(
            "link",
            "<https://api.github.com/users/octocat/events?page=2>; rel=\"next\"",
        )],
        "[]",
    );
    let mut paginator = client
        .paginate_user_events("octocat", &PageParams::default())
        .with_limits(1, 100);
    assert!(paginator.next_page().await.unwrap().is_some());
    assert!(paginator.next_page().await.unwrap().is_none());
    assert!(paginator.is_truncated());
    assert_eq!(transport.request_count(), 1);
}

#[tokio::test]
async fn rate_limit_primary_403_waits_until_reset_then_retries() {
    let (client, transport, time) = setup(retry(1));
    transport.push_json(
        403,
        &[
            ("x-ratelimit-resource", "core"),
            ("x-ratelimit-limit", "5000"),
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1700000030"),
        ],
        &json!({"message":"API rate limit exceeded"}),
    );
    transport.push_json(
        200,
        &[
            ("x-ratelimit-resource", "core"),
            ("x-ratelimit-limit", "5000"),
            ("x-ratelimit-remaining", "4999"),
            ("x-ratelimit-reset", "1700003600"),
        ],
        &user_json("octocat"),
    );

    let outcome = client.get_authenticated_user().await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    assert_eq!(time.sleeps(), vec![Duration::from_secs(30)]);
    assert_eq!(transport.request_count(), 2);
    assert_eq!(
        client.rate_limit_snapshot("core").unwrap().remaining,
        Some(4999)
    );
}

#[tokio::test]
async fn rate_limit_primary_blocks_next_request_without_hammering() {
    let policy = RetryPolicy {
        max_retries: 0,
        max_retry_wait: Duration::from_secs(10),
        ..retry(0)
    };
    let (client, transport, time) = setup(policy);
    transport.push_json(
        403,
        &[
            ("x-ratelimit-resource", "core"),
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1700000100"),
        ],
        &json!({"message":"API rate limit exceeded"}),
    );
    transport.push_json(200, &[], &user_json("octocat"));

    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(
        err.retry_at(),
        Some(SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_100))
    );
    assert_eq!(transport.request_count(), 1);

    // Immediate retry must not send a request: pause > max_retry_wait.
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(transport.request_count(), 1);
    assert!(time.sleeps().is_empty());

    // After the reset instant the next call is allowed again.
    time.advance(Duration::from_secs(100));
    let outcome = client.get_authenticated_user().await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    assert_eq!(transport.request_count(), 2);
}

#[tokio::test]
async fn rate_limit_resources_are_independent() {
    let policy = RetryPolicy {
        max_retries: 0,
        max_retry_wait: Duration::from_secs(10),
        ..retry(0)
    };
    let (client, transport, time) = setup(policy);
    transport.push_json(
        403,
        &[
            ("x-ratelimit-resource", "search"),
            ("x-ratelimit-limit", "30"),
            ("x-ratelimit-remaining", "0"),
            ("x-ratelimit-reset", "1700003600"),
        ],
        &json!({"message":"API rate limit exceeded"}),
    );
    transport.push_json(200, &[], &user_json("octocat"));

    let params = SearchIssuesParams {
        q: "is:issue is:open".to_string(),
        ..Default::default()
    };
    let err = client.search_issues(&params).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(transport.request_count(), 1);

    // Core resource is not blocked by exhausted search quota.
    let outcome = client.get_authenticated_user().await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    assert_eq!(transport.request_count(), 2);
    assert!(time.sleeps().is_empty());
}

#[tokio::test]
async fn rate_limit_429_retry_after_seconds_and_http_date() {
    // Seconds form.
    let (client, transport, time) = setup(retry(1));
    transport.push_json(
        429,
        &[("retry-after", "7"), ("x-ratelimit-resource", "core")],
        &json!({"message":"secondary rate limit"}),
    );
    transport.push_json(200, &[], &user_json("octocat"));
    let _ = client.get_authenticated_user().await.unwrap();
    assert_eq!(time.sleeps(), vec![Duration::from_secs(7)]);
    assert_eq!(transport.request_count(), 2);

    // HTTP-date form.
    let (client, transport, time) = setup(retry(1));
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let date = httpdate::fmt_http_date(now + Duration::from_secs(45));
    transport.push_json(
        429,
        &[("retry-after", &date), ("x-ratelimit-resource", "core")],
        &json!({"message":"secondary rate limit"}),
    );
    transport.push_json(200, &[], &user_json("octocat"));
    let _ = client.get_authenticated_user().await.unwrap();
    assert_eq!(time.sleeps(), vec![Duration::from_secs(45)]);
    assert_eq!(transport.request_count(), 2);
}

#[tokio::test]
async fn secondary_403_uses_retry_after_or_minimum_60s_plus_backoff() {
    // With Retry-After: exact value is honored.
    let (client, transport, time) = setup(retry(1));
    transport.push_json(
        403,
        &[("retry-after", "5"), ("x-ratelimit-remaining", "42")],
        &json!({"message":"You have exceeded a secondary rate limit"}),
    );
    transport.push_json(200, &[], &user_json("octocat"));
    let _ = client.get_authenticated_user().await.unwrap();
    assert_eq!(time.sleeps(), vec![Duration::from_secs(5)]);
    assert_eq!(transport.request_count(), 2);

    // Without Retry-After/reset: at least 60s + exponential backoff.
    let (client, transport, time) = setup(retry(1));
    transport.push_json(
        403,
        &[("x-ratelimit-remaining", "42")],
        &json!({"message":"You have exceeded a secondary rate limit"}),
    );
    transport.push_json(200, &[], &user_json("octocat"));
    let _ = client.get_authenticated_user().await.unwrap();
    assert_eq!(
        time.sleeps(),
        vec![Duration::from_secs(60) + Duration::from_millis(100)]
    );
    assert_eq!(transport.request_count(), 2);

    // If the pause exceeds max_retry_wait, return RateLimited without hammering.
    let policy = RetryPolicy {
        max_retries: 2,
        max_retry_wait: Duration::from_secs(10),
        ..retry(2)
    };
    let (client, transport, time) = setup(policy);
    transport.push_json(
        403,
        &[("x-ratelimit-remaining", "42")],
        &json!({"message":"You have exceeded a secondary rate limit"}),
    );
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    let retry_at = err.retry_at().unwrap();
    assert_eq!(
        retry_at,
        SystemTime::UNIX_EPOCH
            + Duration::from_secs(1_700_000_000 + 60)
            + Duration::from_millis(100)
    );
    assert_eq!(transport.request_count(), 1);
    assert!(time.sleeps().is_empty());
    // A subsequent call is also gated by the global pause (no request sent).
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(transport.request_count(), 1);
}

#[tokio::test]
async fn five_xx_retries_are_bounded_with_backoff_and_jitter() {
    let (client, transport, time) = setup(retry(2));
    transport.push_json(500, &[], &json!({"message":"boom"}));
    transport.push_json(502, &[], &json!({"message":"bad gateway"}));
    transport.push_json(200, &[], &user_json("octocat"));

    let outcome = client.get_authenticated_user().await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    assert_eq!(transport.request_count(), 3);
    // jitter disabled in retry(2): 100ms, 200ms.
    assert_eq!(
        time.sleeps(),
        vec![Duration::from_millis(100), Duration::from_millis(200)]
    );

    // Exhausted retries stop at max_retries + 1 attempts.
    let (client, transport, time) = setup(retry(2));
    for _ in 0..3 {
        transport.push_json(503, &[], &json!({"message":"unavailable"}));
    }
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Server);
    match &err {
        GitHubError::Server {
            status, attempts, ..
        } => {
            assert_eq!(*status, 503);
            assert_eq!(*attempts, 3);
        }
        other => panic!("unexpected error variant: {other:?}"),
    }
    assert_eq!(transport.request_count(), 3);
    assert_eq!(time.sleeps().len(), 2);

    // Jittered backoff is deterministic with FixedJitter(0.5): 0.75 * exponential.
    let jittered = RetryPolicy {
        jitter: true,
        ..retry(1)
    };
    let (client, transport, time) = setup(jittered);
    transport.push_json(500, &[], &json!({"message":"boom"}));
    transport.push_json(200, &[], &user_json("octocat"));
    let _ = client.get_authenticated_user().await.unwrap();
    assert_eq!(time.sleeps(), vec![Duration::from_millis(75)]);
}

#[tokio::test]
async fn network_errors_and_timeouts_are_bounded_and_redacted() {
    let (client, transport, time) = setup(retry(1));
    transport.push_error(TransportError::Network {
        message: format!("connection reset while using {TOKEN}"),
    });
    transport.push_json(200, &[], &user_json("octocat"));
    let _ = client.get_authenticated_user().await.unwrap();
    assert_eq!(time.sleeps(), vec![Duration::from_millis(100)]);
    assert_eq!(transport.request_count(), 2);

    let (client, transport, time) = setup(retry(1));
    transport.push_error(TransportError::Network {
        message: format!("offline; bearer {TOKEN}"),
    });
    transport.push_error(TransportError::Network {
        message: format!("still offline; token {TOKEN}"),
    });
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Network);
    match &err {
        GitHubError::Network { attempts, message } => {
            assert_eq!(*attempts, 2);
            assert!(!message.contains(TOKEN));
            assert!(message.contains("[REDACTED]"));
        }
        other => panic!("unexpected error: {other:?}"),
    }
    assert!(!format!("{err:?}").contains(TOKEN));
    assert!(!err.to_string().contains(TOKEN));
    assert_eq!(transport.request_count(), 2);
    assert_eq!(time.sleeps(), vec![Duration::from_millis(100)]);

    let (client, transport, _time) = setup(retry(1));
    transport.push_error(TransportError::Timeout);
    transport.push_error(TransportError::Timeout);
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Timeout);
    match &err {
        GitHubError::Timeout { attempts, .. } => assert_eq!(*attempts, 2),
        other => panic!("unexpected error: {other:?}"),
    }
    assert_eq!(transport.request_count(), 2);
}

#[tokio::test]
async fn error_statuses_are_classified_and_not_retried() {
    let (client, transport, time) = setup(retry(2));
    type ErrorCase<'a> = (u16, Vec<(&'a str, &'a str)>, Value, ErrorKind);
    let cases: Vec<ErrorCase<'_>> = vec![
        (
            401,
            vec![],
            json!({"message": format!("Bad credentials {TOKEN}")}),
            ErrorKind::Authentication,
        ),
        (
            403,
            vec![("x-accepted-github-permissions", "issues=read")],
            json!({"message":"Resource not accessible by integration"}),
            ErrorKind::PermissionDenied,
        ),
        (
            404,
            vec![],
            json!({"message":"Not Found"}),
            ErrorKind::NotFound,
        ),
        (410, vec![], json!({"message":"Gone"}), ErrorKind::Gone),
        (
            422,
            vec![],
            json!({"message":"Validation Failed"}),
            ErrorKind::Validation,
        ),
        (
            400,
            vec![],
            json!({"message":"Bad Request"}),
            ErrorKind::Validation,
        ),
        (
            418,
            vec![],
            json!({"message":"I'm a teapot"}),
            ErrorKind::UnexpectedStatus,
        ),
    ];
    for (status, headers, body, expected_kind) in cases {
        transport.push_json(status, &headers, &body);
        let before = transport.request_count();
        let err = client.get_user("octocat").await.unwrap_err();
        assert_eq!(err.kind(), expected_kind, "status {status}: {err:?}");
        assert_eq!(
            transport.request_count(),
            before + 1,
            "status {status} retried"
        );
        assert!(!err.to_string().contains(TOKEN));
        assert!(!format!("{err:?}").contains(TOKEN));
        if let GitHubError::PermissionDenied {
            accepted_permissions,
            ..
        } = &err
        {
            assert_eq!(accepted_permissions.as_deref(), Some("issues=read"));
        }
    }
    assert!(time.sleeps().is_empty());

    transport.push_response(200, &[], "{not json");
    let err = client.get_user("octocat").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidResponse);
    assert!(!err.to_string().contains(TOKEN));
}

#[tokio::test]
async fn cancellation_before_request_during_transport_and_during_backoff() {
    // Cancelled before sending: no request is made.
    let (client, transport, _time) = setup(retry(2));
    let token = CancellationToken::new();
    token.cancel();
    let err = client
        .get_authenticated_user_cancellable(Some(&token))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Cancelled);
    assert_eq!(transport.request_count(), 0);

    // Client-wide shutdown cancels all future requests.
    let (client, transport, _time) = setup(retry(2));
    client.cancel_all();
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Cancelled);
    assert_eq!(transport.request_count(), 0);
    assert!(client.is_cancelled());

    // In-flight transport cancellation.
    let (client, _transport, _time) = setup(retry(2));
    let started = Arc::new(tokio::sync::Notify::new());
    let client_for_pending = GitHubClient::from_parts(
        base_config(retry(2)),
        ClientDependencies::new(
            Arc::new(PendingTransport {
                started: Arc::clone(&started),
            }),
            Arc::new(StaticTokenProvider::bearer(TOKEN)),
        ),
    );
    let _ = client; // keep helper used
    let cancel = CancellationToken::new();
    let pending_request = tokio::spawn({
        let client = client_for_pending.clone();
        let cancel = cancel.clone();
        async move {
            client
                .get_authenticated_user_cancellable(Some(&cancel))
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(1), started.notified())
        .await
        .expect("request should reach the transport");
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), pending_request)
        .await
        .expect("cancellation should resolve the request")
        .expect("request task should not panic");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);

    // Cancellation while sleeping between retries.
    let (client, transport, time) = setup(retry(2));
    time.set_block_sleeps(true);
    transport.push_json(503, &[], &json!({"message":"unavailable"}));
    let cancel = CancellationToken::new();
    let sleeping_request = tokio::spawn({
        let client = client.clone();
        let cancel = cancel.clone();
        async move {
            client
                .get_authenticated_user_cancellable(Some(&cancel))
                .await
        }
    });
    tokio::time::timeout(Duration::from_secs(1), async {
        while transport.request_count() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("request should reach the transport before cancel");
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(1), sleeping_request)
        .await
        .expect("cancellation should interrupt backoff sleep")
        .expect("request task should not panic");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
    assert_eq!(transport.request_count(), 1);
}

struct PendingTransport {
    started: Arc<tokio::sync::Notify>,
}

impl Transport for PendingTransport {
    fn send<'a>(&'a self, _request: HttpRequest) -> TransportFuture<'a> {
        let started = Arc::clone(&self.started);
        Box::pin(async move {
            started.notify_one();
            std::future::pending().await
        })
    }
}

#[tokio::test]
async fn typed_installations_issues_timeline_and_pull_requests() {
    let (client, transport, _time) = setup(retry(0));
    // Installations wrapper page.
    transport.push_json(
        200,
        &[],
        &json!({
            "total_count": 1,
            "installations": [{
                "id": 55,
                "account": {"login": "acme", "id": 7, "type": "Organization"},
                "repository_selection": "selected",
                "permissions": {"metadata": "read", "issues": "read"},
                "target_type": "Organization"
            }]
        }),
    );
    let page = client
        .list_user_installations(&PageParams::default())
        .await
        .unwrap();
    match page {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data.total_count, 1);
            assert_eq!(data.installations[0].id, 55);
            assert_eq!(
                data.installations[0]
                    .permissions
                    .get("issues")
                    .map(String::as_str),
                Some("read")
            );
            assert_eq!(data.item_count(), 1);
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    // Repo issues with Issue Fields Priority and a PR marker.
    transport.push_json(
        200,
        &[],
        &json!([
            {
                "id": 1001,
                "node_id": "I_1",
                "number": 12,
                "title": "Fix widget",
                "state": "open",
                "assignees": [{"login":"octocat","id":1}],
                "labels": [{"id":1,"name":"bug","color":"ff0000"}],
                "created_at": "2026-12-29T10:00:00Z",
                "updated_at": "2026-12-29T11:00:00Z",
                "issue_field_values": [{
                    "issue_field_id": 9,
                    "issue_field_name": "Priority",
                    "data_type": "single_select",
                    "value": "High",
                    "single_select_option": {"id": 2, "name": "High", "color": "red"}
                }]
            },
            {
                "id": 1002,
                "number": 13,
                "title": "PR as issue list item",
                "state": "open",
                "pull_request": {"url":"https://api.github.com/repos/octo/hello/pulls/13"}
            }
        ]),
    );
    let issues = client
        .list_repo_issues("octo", "hello", &IssueListParams::default())
        .await
        .unwrap();
    match issues {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data.len(), 2);
            assert_eq!(data[0].issue_field_values.len(), 1);
            assert_eq!(
                data[0].issue_field_values[0].issue_field_name.as_deref(),
                Some("Priority")
            );
            assert_eq!(
                data[0].issue_field_values[0]
                    .single_select_option
                    .as_ref()
                    .and_then(|o| o.name.as_deref()),
                Some("High")
            );
            assert!(data[1].pull_request.is_some());
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    // Timeline event from a direct user review request.
    transport.push_json(
        200,
        &[],
        &json!([{
            "id": 77,
            "node_id": "EV_77",
            "event": "review_requested",
            "actor": {"login": "alice", "id": 5},
            "requested_reviewer": {"login": "octocat", "id": 1},
            "created_at": "2026-12-29T12:00:00Z"
        }]),
    );
    let timeline = client
        .list_issue_timeline("octo", "hello", 13, &TimelineParams::default())
        .await
        .unwrap();
    match timeline {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data[0].event.as_deref(), Some("review_requested"));
            assert_eq!(
                data[0]
                    .requested_reviewer
                    .as_ref()
                    .map(|u| u.login.as_str()),
                Some("octocat")
            );
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    // Requested reviewers split into direct users and teams.
    transport.push_json(
        200,
        &[],
        &json!({
            "users": [{"login":"octocat","id":1}],
            "teams": [{"id":9,"name":"Core","slug":"core"}]
        }),
    );
    let reviewers = client
        .get_requested_reviewers("octo", "hello", 13)
        .await
        .unwrap();
    match reviewers {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data.users.len(), 1);
            assert_eq!(data.teams.len(), 1);
            assert_eq!(data.teams[0].slug.as_deref(), Some("core"));
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    // All requests so far were authenticated GETs only.
    for request in transport.requests() {
        assert_eq!(request.method, http::Method::GET);
        assert!(request.headers.contains_key("authorization"));
        assert!(!request.url.path().contains("notifications"));
        assert!(!request.url.path().contains("projectsV2"));
    }
}

#[tokio::test]
async fn typed_projects_v2_fields_items_and_search() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(
        200,
        &[],
        &json!([{
            "id": 2,
            "node_id": "PVT_2",
            "number": 2,
            "title": "Roadmap",
            "description": "Org roadmap",
            "public": true,
            "state": "open",
            "is_template": false,
            "owner": {"login":"acme","id":7,"type":"Organization"},
            "creator": {"login":"octocat","id":1},
            "closed_at": null
        }]),
    );
    let projects = client
        .list_org_projects_v2("acme", &ProjectListParams::default())
        .await
        .unwrap();
    match projects {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data[0].number, 2);
            assert_eq!(data[0].state.as_deref(), Some("open"));
            assert_eq!(data[0].owner.as_ref().unwrap().login, "acme");
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    transport.push_json(
        200,
        &[],
        &json!([{
            "id": 12345,
            "node_id": "PVTF_1",
            "name": "Priority",
            "data_type": "single_select",
            "options": [
                {"id":"option_1","name":{"raw":"High","html":"High"},"color":"RED"},
                {"id":"option_2","name":"Low","color":"GREEN"}
            ]
        }]),
    );
    let fields = client
        .list_org_project_v2_fields("acme", 2, &CursorParams::default())
        .await
        .unwrap();
    match fields {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data[0].name, "Priority");
            assert_eq!(data[0].options[0].name.raw(), "High");
            assert_eq!(data[0].options[1].name.raw(), "Low");
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    transport.push_json(
        200,
        &[],
        &json!([
            {
                "id": 13,
                "node_id": "PVTI_13",
                "content_type": "DraftIssue",
                "archived_at": "2026-12-01T00:00:00Z",
                "content": {"title": "Draft"},
                "fields": [
                    {"id": 12345, "name": "Priority", "data_type": "single_select", "value": {"name": {"raw": "High"}}}
                ]
            },
            {
                "id": 14,
                "node_id": "PVTI_14",
                "content_type": "FutureThing",
                "archived_at": null,
                "fields": []
            }
        ]),
    );
    let items = client
        .list_org_project_v2_items(
            "acme",
            2,
            &ProjectItemParams {
                fields: vec!["12345".to_string(), "67890".to_string()],
                ..Default::default()
            },
        )
        .await
        .unwrap();
    match items {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data[0].content_type, Some(ProjectV2ContentType::DraftIssue));
            assert!(data[0].archived_at.is_some());
            assert_eq!(
                data[0].fields[0].data_type.as_deref(),
                Some("single_select")
            );
            assert_eq!(data[1].content_type, Some(ProjectV2ContentType::Unknown));
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }
    let requests = transport.requests();
    let items_request = requests.last().unwrap();
    assert!(items_request
        .url
        .query()
        .unwrap()
        .contains("fields=12345%2C67890"));

    // Search requires is:issue / is:pull-request and does not send otherwise.
    let before = transport.request_count();
    let missing = SearchIssuesParams {
        q: "assignee:octocat".to_string(),
        ..Default::default()
    };
    let err = client.search_issues(&missing).await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert_eq!(transport.request_count(), before);

    transport.push_json(
        200,
        &[],
        &json!({
            "total_count": 2,
            "incomplete_results": true,
            "items": [{"id": 1, "number": 1, "title": "one", "state": "open"}]
        }),
    );
    let valid = SearchIssuesParams {
        q: "is:issue mentions:octocat".to_string(),
        per_page: Some(10),
        ..Default::default()
    };
    let result = client.search_issues(&valid).await.unwrap();
    match result {
        FetchOutcome::Modified { data, meta } => {
            assert!(data.incomplete_results);
            assert_eq!(data.total_count, 2);
            assert_eq!(data.items.len(), 1);
            assert_eq!(data.item_count(), 1);
            assert_eq!(meta.status, 200);
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }
    let request = transport.requests().last().unwrap().clone();
    assert_eq!(request.url.path(), "/search/issues");
    let query = request.url.query().unwrap();
    assert!(query.contains("q=is%3Aissue+mentions%3Aoctocat"));
    assert!(query.contains("per_page=10"));
}

#[tokio::test]
async fn typed_rate_limit_and_release_dtos() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(
        200,
        &[],
        &json!({
            "resources": {
                "core": {"limit":5000,"remaining":4999,"reset":1700003600,"used":1,"resource":"core"},
                "search": {"limit":30,"remaining":30,"reset":1700000060,"used":0,"resource":"search"},
                "graphql": {"limit":5000,"remaining":4900,"reset":1700003600,"used":100,"resource":"graphql"},
                "code_search": {"limit":10,"remaining":10,"reset":1700000060,"used":0,"resource":"code_search"}
            },
            "rate": {"limit":5000,"remaining":4999,"reset":1700003600,"used":1,"resource":"core"}
        }),
    );
    let rate = client.get_rate_limit().await.unwrap();
    match rate {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data.resources.core.as_ref().unwrap().remaining, 4999);
            assert_eq!(data.resources.search.as_ref().unwrap().limit, 30);
            assert_eq!(data.resources.graphql.as_ref().unwrap().remaining, 4900);
            assert_eq!(data.resources.extra.get("code_search").unwrap().limit, 10);
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    transport.push_json(
        200,
        &[],
        &json!({
            "id": 99,
            "tag_name": "v1.2.3",
            "name": "v1.2.3",
            "body": "Release notes",
            "html_url": "https://github.com/IKMiuq/githubDesktopWidget/releases/tag/v1.2.3",
            "draft": false,
            "prerelease": false,
            "published_at": "2026-12-30T00:00:00Z"
        }),
    );
    let release = client
        .get_latest_release("IKMiuq", "githubDesktopWidget")
        .await
        .unwrap();
    match release {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data.tag_name, "v1.2.3");
            assert_eq!(
                data.html_url.as_deref(),
                Some("https://github.com/IKMiuq/githubDesktopWidget/releases/tag/v1.2.3")
            );
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }
    assert!(transport
        .requests()
        .iter()
        .all(|r| r.method == http::Method::GET));
}

fn contributions_json(level: &str) -> Value {
    json!({
        "data": {
            "viewer": {
                "login": "octocat",
                "contributionsCollection": {
                    "contributionCalendar": {
                        "totalContributions": 3,
                        "weeks": [{
                            "contributionDays": [
                                {"date":"2026-12-28","contributionCount":2,"contributionLevel":level},
                                {"date":"2026-12-29","contributionCount":1,"contributionLevel":"NONE"}
                            ]
                        }]
                    },
                    "contributionYears": [2026],
                    "hasAnyRestrictedContributions": true,
                    "earliestRestrictedContributionDate": "2026-01-01",
                    "latestRestrictedContributionDate": "2026-12-29"
                }
            },
            "rateLimit": {"limit":5000,"remaining":4999,"used":1,"resetAt":"2026-12-30T12:00:00Z","cost":1}
        }
    })
}

#[tokio::test]
async fn graphql_contributions_complete_partial_and_unknown_enum() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(200, &[], &contributions_json("FOURTH_QUARTILE"));
    let outcome = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap();
    assert!(!outcome.is_partial());
    let data = outcome.data().unwrap();
    assert_eq!(data.viewer.login.as_deref(), Some("octocat"));
    assert_eq!(
        data.viewer
            .contributions_collection
            .contribution_calendar
            .total_contributions,
        3
    );
    assert_eq!(
        data.viewer
            .contributions_collection
            .contribution_calendar
            .weeks[0]
            .contribution_days[0]
            .contribution_level,
        Some(ContributionLevel::FourthQuartile)
    );
    assert_eq!(
        data.viewer
            .contributions_collection
            .has_any_restricted_contributions,
        Some(true)
    );
    assert_eq!(outcome.rate_limit().unwrap().cost, Some(1));

    let request = transport.requests()[0].clone();
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(request.url.as_str(), "https://api.github.com/graphql");
    assert_eq!(
        request
            .headers
            .get("content-type")
            .unwrap()
            .to_str()
            .unwrap(),
        "application/json"
    );
    assert_eq!(
        request
            .headers
            .get("authorization")
            .unwrap()
            .to_str()
            .unwrap(),
        format!("Bearer {TOKEN}")
    );
    assert!(!request.headers.contains_key("x-github-api-version"));
    assert!(!request.headers.contains_key("if-none-match"));
    let body: Value = serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
    assert!(body["query"]
        .as_str()
        .unwrap()
        .contains("contributionsCollection"));
    assert_eq!(body["variables"]["from"], "2026-12-28T00:00:00Z");
    assert_eq!(body["variables"]["to"], "2026-12-30T00:00:00Z");

    // Unknown contribution level maps to neutral Unknown, not an error.
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(200, &[], &contributions_json("FUTURE_LEVEL"));
    let outcome = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap();
    assert_eq!(
        outcome
            .data()
            .unwrap()
            .viewer
            .contributions_collection
            .contribution_calendar
            .weeks[0]
            .contribution_days[0]
            .contribution_level,
        Some(ContributionLevel::Unknown)
    );

    // 200 with data + errors is Partial, never Complete.
    let (client, transport, _time) = setup(retry(0));
    let mut partial = contributions_json("FOURTH_QUARTILE");
    partial["errors"] = json!([{"message":"partial failure", "type":"PARTIAL"}]);
    transport.push_json(200, &[], &partial);
    let outcome = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap();
    assert!(outcome.is_partial());
    assert!(outcome.data().is_some());
    assert_eq!(outcome.errors().len(), 1);
    assert_eq!(outcome.errors()[0].message, "partial failure");

    // GraphQL has no ETag/304: a second call posts again without validators.
    transport.push_json(200, &[], &contributions_json("FIRST_QUARTILE"));
    let _ = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap();
    let requests = transport.requests();
    assert_eq!(requests.len(), 2);
    assert!(requests.iter().all(|r| r.method == http::Method::POST));
    assert!(requests
        .iter()
        .all(|r| !r.headers.contains_key("if-none-match")));
}

#[tokio::test]
async fn graphql_rate_limit_and_auth_vs_permission_errors() {
    // 200 with errors + rateLimit exhausted => RateLimited, not success.
    let (client, transport, _time) = setup(retry(2));
    transport.push_json(
        200,
        &[],
        &json!({
            "data": {"rateLimit": {"limit":5000,"remaining":0,"used":5000,"resetAt":"2026-12-30T12:00:00Z","cost":1}},
            "errors": [{"message":"API rate limit exceeded","type":"RATE_LIMITED"}]
        }),
    );
    let err = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(transport.request_count(), 1);
    assert!(client.rate_limit_snapshot("graphql").is_some());

    // GraphQL 401 with permission wording => PermissionDenied.
    let (client, transport, _time) = setup(retry(2));
    transport.push_json(
        401,
        &[],
        &json!({"errors":[{"message":"Resource not accessible by integration"}]}),
    );
    let err = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::PermissionDenied);
    assert_eq!(transport.request_count(), 1);

    // GraphQL 401 with credential wording => Authentication (no retry loop).
    let (client, transport, _time) = setup(retry(2));
    transport.push_json(401, &[], &json!({"message":"Bad credentials"}));
    let err = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Authentication);
    assert_eq!(transport.request_count(), 1);

    // GraphQL 403 secondary rate limit => RateLimited.
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(
        403,
        &[("retry-after", "30"), ("x-ratelimit-resource", "graphql")],
        &json!({"message":"You have exceeded a secondary rate limit"}),
    );
    let err = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::RateLimited);
    assert_eq!(transport.request_count(), 1);

    // Mutations are rejected before any request is sent.
    let (client, transport, _time) = setup(retry(0));
    let err = client
        .graphql_query::<Value, _>(
            "mutation { createIssue(input: {}) { issue { id } } }",
            json!({}),
        )
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert_eq!(transport.request_count(), 0);

    // Anonymous GraphQL is rejected without sending a request.
    let transport = MockTransport::new();
    let anonymous = GitHubClient::from_parts(
        base_config(retry(0)),
        ClientDependencies::new(
            Arc::new(transport.clone()),
            Arc::new(StaticTokenProvider::anonymous()),
        ),
    );
    let err = anonymous
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Authentication);
    assert_eq!(transport.request_count(), 0);
}

#[tokio::test]
async fn graphql_error_only_and_partial_without_usable_data() {
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(
        200,
        &[],
        &json!({"errors":[{"message":"validation failed","type":"VALIDATION"}]}),
    );
    let err = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::GraphQl);
    match &err {
        GitHubError::GraphQl {
            partial, errors, ..
        } => {
            assert!(!partial);
            assert_eq!(errors.len(), 1);
        }
        other => panic!("unexpected error: {other:?}"),
    }

    // Partial response with malformed data for T -> Partial { data: None, errors }.
    let (client, transport, _time) = setup(retry(0));
    transport.push_json(
        200,
        &[],
        &json!({"data":{"viewer":"not-an-object"},"errors":[{"message":"partial"}]}),
    );
    let outcome = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap();
    assert!(outcome.is_partial());
    assert!(outcome.data().is_none());
}

#[tokio::test]
async fn anonymous_public_client_sends_no_authorization_header() {
    let transport = MockTransport::new();
    transport.push_json(200, &[], &user_json("octocat"));
    let client = GitHubClient::from_parts(
        base_config(retry(0)),
        ClientDependencies::new(
            Arc::new(transport.clone()),
            Arc::new(StaticTokenProvider::anonymous()),
        ),
    );
    let outcome = client.get_user("octocat").await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    let request = &transport.requests()[0];
    assert!(!request.headers.contains_key("authorization"));
    assert_eq!(
        request.headers.get("accept").unwrap().to_str().unwrap(),
        "application/vnd.github+json"
    );
}

#[tokio::test]
async fn raw_url_fetch_rejects_off_origin_without_leaking_token() {
    let (client, transport, _time) = setup(retry(0));
    let url = url::Url::parse("https://evil.example/steal").unwrap();
    let err = client
        .get_json_url_cancellable::<Value>(url, None)
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    assert!(err.to_string().contains("evil.example"));
    assert!(!err.to_string().contains(TOKEN));
    assert_eq!(transport.request_count(), 0);
}

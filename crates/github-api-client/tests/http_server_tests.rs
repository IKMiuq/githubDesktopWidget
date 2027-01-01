use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, ResponseTemplate};

use github_api_client::*;

const TOKEN: &str = "test-access-token";

fn config(server: &MockServer, retry: RetryPolicy) -> ClientConfig {
    ClientConfig::new()
        .with_api_base_url_str(&server.uri())
        .unwrap()
        .with_user_agent("github-desktop-widget-tests/0.1")
        .with_retry_policy(retry)
}

fn no_retry() -> RetryPolicy {
    RetryPolicy {
        max_retries: 0,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(5),
    }
}

fn client_for(server: &MockServer, retry: RetryPolicy) -> GitHubClient {
    GitHubClient::with_reqwest(
        config(server, retry),
        Arc::new(StaticTokenProvider::bearer(TOKEN).with_namespace("wiremock-user")),
    )
    .unwrap()
}

fn user_json(login: &str) -> Value {
    json!({
        "login": login,
        "id": 1,
        "avatar_url": "https://avatars.example.test/1",
        "html_url": format!("https://github.com/{login}"),
        "name": "The Octocat",
        "public_repos": 2,
        "type": "User"
    })
}

#[tokio::test]
async fn rest_request_headers_and_typed_parsing_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .and(header("authorization", "Bearer test-access-token"))
        .and(header("accept", "application/vnd.github+json"))
        .and(header("x-github-api-version", "2026-03-10"))
        .respond_with(ResponseTemplate::new(200).set_body_json(user_json("octocat")))
        .mount(&server)
        .await;

    let client = client_for(&server, no_retry());
    let outcome = client.get_authenticated_user().await.unwrap();
    match outcome {
        FetchOutcome::Modified { data, .. } => {
            assert_eq!(data.login, "octocat");
            assert_eq!(data.id, 1);
        }
        FetchOutcome::NotModified { .. } => panic!("unexpected 304"),
    }

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, http::Method::GET);
    assert_eq!(request.url.path(), "/user");
    let authorization = request
        .headers
        .get("authorization")
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(authorization, format!("Bearer {TOKEN}"));
    assert!(!authorization.starts_with("token "));
    assert!(!request
        .headers
        .get("user-agent")
        .unwrap()
        .to_str()
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn etag_conditional_304_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/octocat"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(user_json("octocat"))
                .insert_header("etag", "\"etag-1\"")
                .insert_header("last-modified", "Wed, 21 Oct 2015 07:28:00 GMT"),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/octocat"))
        .and(header("if-none-match", "\"etag-1\""))
        .respond_with(ResponseTemplate::new(304))
        .mount(&server)
        .await;

    let client = client_for(&server, no_retry());
    let first = client.get_user("octocat").await.unwrap();
    assert!(matches!(first, FetchOutcome::Modified { .. }));
    assert_eq!(first.meta().etag.as_deref(), Some("\"etag-1\""));

    let second = client.get_user("octocat").await.unwrap();
    assert!(second.is_not_modified());
    assert!(second.clone().into_data().is_none());
    assert_eq!(second.meta().etag.as_deref(), Some("\"etag-1\""));

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(
        requests[1]
            .headers
            .get("if-none-match")
            .unwrap()
            .to_str()
            .unwrap(),
        "\"etag-1\""
    );
    assert_eq!(
        requests[1]
            .headers
            .get("if-modified-since")
            .unwrap()
            .to_str()
            .unwrap(),
        "Wed, 21 Oct 2015 07:28:00 GMT"
    );
}

#[tokio::test]
async fn pagination_over_http_follows_link_header() {
    let server = MockServer::start().await;
    let page1_url = format!("{}/repos/octo/hello/issues?page=2&per_page=1", server.uri());
    Mock::given(method("GET"))
        .and(path("/repos/octo/hello/issues"))
        .and(query_param("page", "1"))
        .respond_with(
            ResponseTemplate::new(200)
                .insert_header("link", format!("<{page1_url}>; rel=\"next\""))
                .set_body_json(json!([{"id":1,"number":1,"title":"one","state":"open"}])),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/repos/octo/hello/issues"))
        .and(query_param("page", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"id":2,"number":2,"title":"two","state":"open"}
        ])))
        .mount(&server)
        .await;

    let client = client_for(&server, no_retry());
    let params = IssueListParams {
        page: Some(1),
        per_page: Some(1),
        ..Default::default()
    };
    let mut paginator = client.paginate_repo_issues("octo", "hello", &params);
    let pages = paginator.collect_all().await.unwrap();
    assert_eq!(pages.len(), 2);
    let mut titles = Vec::new();
    for page in pages {
        if let FetchOutcome::Modified { data, .. } = page {
            titles.extend(data.into_iter().map(|issue| issue.title));
        }
    }
    assert_eq!(titles, vec!["one", "two"]);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].url.query(), Some("page=1&per_page=1"));
    assert_eq!(requests[1].url.query(), Some("page=2&per_page=1"));
}

#[tokio::test]
async fn rate_limit_429_retry_after_over_http_retries_then_succeeds() {
    let server = MockServer::start().await;
    let retry_policy = RetryPolicy {
        max_retries: 1,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(5),
    };
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(
            ResponseTemplate::new(429)
                .insert_header("retry-after", "0")
                .insert_header("x-ratelimit-resource", "core")
                .set_body_json(json!({"message":"secondary rate limit"})),
        )
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(200).set_body_json(user_json("octocat")))
        .mount(&server)
        .await;

    let client = client_for(&server, retry_policy);
    let outcome = client.get_authenticated_user().await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 2);
}

#[tokio::test]
async fn http_error_statuses_map_to_typed_non_retried_errors() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/unauth"))
        .respond_with(
            ResponseTemplate::new(401).set_body_json(json!({"message":"Bad credentials"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/forbidden"))
        .respond_with(
            ResponseTemplate::new(403)
                .insert_header("x-accepted-github-permissions", "issues=read")
                .set_body_json(json!({"message":"Resource not accessible by integration"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/missing"))
        .respond_with(ResponseTemplate::new(404).set_body_json(json!({"message":"Not Found"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/gone"))
        .respond_with(ResponseTemplate::new(410).set_body_json(json!({"message":"Gone"})))
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/invalid"))
        .respond_with(
            ResponseTemplate::new(422).set_body_json(json!({"message":"Validation Failed"})),
        )
        .mount(&server)
        .await;
    Mock::given(method("GET"))
        .and(path("/users/broken"))
        .respond_with(ResponseTemplate::new(200).set_body_string("{not json"))
        .mount(&server)
        .await;

    let client = client_for(&server, no_retry());
    let checks = [
        ("unauth", ErrorKind::Authentication),
        ("forbidden", ErrorKind::PermissionDenied),
        ("missing", ErrorKind::NotFound),
        ("gone", ErrorKind::Gone),
        ("invalid", ErrorKind::Validation),
        ("broken", ErrorKind::InvalidResponse),
    ];
    for (username, expected) in checks {
        let err = client.get_user(username).await.unwrap_err();
        assert_eq!(err.kind(), expected, "{username}: {err:?}");
        if let GitHubError::PermissionDenied {
            accepted_permissions,
            ..
        } = &err
        {
            assert_eq!(accepted_permissions.as_deref(), Some("issues=read"));
        }
    }
    let requests = server.received_requests().await.unwrap();
    // Exactly one request per call: no retries for 4xx or parse errors.
    assert_eq!(requests.len(), checks.len());
    assert!(requests.iter().all(|r| r.method == http::Method::GET));
}

#[tokio::test]
async fn server_error_retries_are_bounded_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/user"))
        .respond_with(ResponseTemplate::new(503).set_body_json(json!({"message":"unavailable"})))
        .mount(&server)
        .await;

    let retry_policy = RetryPolicy {
        max_retries: 2,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(5),
    };
    let client = client_for(&server, retry_policy);
    let err = client.get_authenticated_user().await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Server);
    match err {
        GitHubError::Server {
            status, attempts, ..
        } => {
            assert_eq!(status, 503);
            assert_eq!(attempts, 3);
        }
        other => panic!("unexpected error: {other:?}"),
    }
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn graphql_request_contract_and_partial_200_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/graphql"))
        .and(header("authorization", "Bearer test-access-token"))
        .and(header("content-type", "application/json"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "data": {
                "viewer": {
                    "login": "octocat",
                    "contributionsCollection": {
                        "contributionCalendar": {"totalContributions": 1, "weeks": []},
                        "contributionYears": [2026],
                        "hasAnyRestrictedContributions": false
                    }
                },
                "rateLimit": {"limit":5000,"remaining":4999,"used":1,"resetAt":"2026-12-30T12:00:00Z","cost":1}
            },
            "errors": [{"message":"partial failure","type":"PARTIAL"}]
        })))
        .mount(&server)
        .await;

    let client = client_for(&server, no_retry());
    let outcome = client
        .fetch_contributions("2026-12-28T00:00:00Z", "2026-12-30T00:00:00Z")
        .await
        .unwrap();
    assert!(outcome.is_partial());
    assert_eq!(outcome.errors().len(), 1);
    assert!(outcome.data().is_some());

    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, http::Method::POST);
    assert_eq!(request.url.path(), "/graphql");
    assert!(!request.headers.contains_key("x-github-api-version"));
    assert!(!request.headers.contains_key("if-none-match"));
    let body: Value = request.body_json().unwrap();
    assert!(body["query"]
        .as_str()
        .unwrap()
        .contains("contributionsCollection"));
    assert_eq!(body["variables"]["from"], "2026-12-28T00:00:00Z");
    assert_eq!(body["variables"]["to"], "2026-12-30T00:00:00Z");

    // Mutation is rejected locally: no new request reaches the server.
    let err = client
        .graphql_query::<Value, _>("mutation { x }", json!({}))
        .await
        .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::InvalidRequest);
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
}

#[tokio::test]
async fn timeout_and_cancellation_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/slow"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_json(user_json("slow")),
        )
        .mount(&server)
        .await;

    let retry_policy = RetryPolicy {
        max_retries: 0,
        base_delay: Duration::from_millis(10),
        max_delay: Duration::from_millis(50),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(5),
    };
    let client = GitHubClient::with_reqwest(
        config(&server, retry_policy.clone()).with_timeouts(Duration::from_millis(50)),
        Arc::new(StaticTokenProvider::bearer(TOKEN).with_namespace("timeout")),
    )
    .unwrap();
    let started = Instant::now();
    let err = client.get_user("slow").await.unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Timeout);
    assert!(started.elapsed() < Duration::from_secs(1));

    // Cancellation while the request is in flight aborts it promptly.
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/slow-cancel"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_delay(Duration::from_millis(300))
                .set_body_json(user_json("slow-cancel")),
        )
        .mount(&server)
        .await;
    let client = client_for(&server, retry_policy);
    let cancel = CancellationToken::new();
    let cancel_clone = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(25)).await;
        cancel_clone.cancel();
    });
    let started = Instant::now();
    let result = tokio::time::timeout(
        Duration::from_secs(1),
        client.get_user_cancellable("slow-cancel", Some(&cancel)),
    )
    .await
    .expect("cancellation should resolve promptly");
    assert_eq!(result.unwrap_err().kind(), ErrorKind::Cancelled);
    assert!(started.elapsed() < Duration::from_millis(250));
}

#[tokio::test]
async fn anonymous_public_request_has_no_authorization_over_http() {
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path("/users/octocat"))
        .respond_with(ResponseTemplate::new(200).set_body_json(user_json("octocat")))
        .mount(&server)
        .await;

    let client = GitHubClient::anonymous_with_reqwest(config(&server, no_retry())).unwrap();
    let outcome = client.get_user("octocat").await.unwrap();
    assert!(matches!(outcome, FetchOutcome::Modified { .. }));
    let requests = server.received_requests().await.unwrap();
    assert_eq!(requests.len(), 1);
    assert!(!requests[0].headers.contains_key("authorization"));
    assert_eq!(
        requests[0]
            .headers
            .get("x-github-api-version")
            .unwrap()
            .to_str()
            .unwrap(),
        "2026-03-10"
    );
}

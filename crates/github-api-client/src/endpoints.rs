//! Typed read-only endpoint methods for the MVP GitHub API surface.
//!
//! Deliberately absent (per feasibility report / PRD AC-API-2/3 and SEC-1):
//! Notifications API, personal Projects v2, `/installation/repositories`,
//! org Events, Issue Fields definition endpoints, all write requests, OAuth
//! Device Flow and app-side token revoke endpoints.

use tokio_util::sync::CancellationToken;

use crate::client::{GitHubClient, GraphQlOutcome};
use crate::error::{GitHubError, Result};
use crate::models::{
    ContributionQueryVariables, ContributionsData, GitHubEvent, GitHubUser,
    InstallationRepositoriesPage, Issue, IssueComment, IssueFieldValue, ProjectV2, ProjectV2Field,
    ProjectV2Item, PullRequest, PullRequestComment, PullRequestReview, RateLimitOverview, Release,
    Repository, RequestedReviewers, SearchResult, TimelineEvent, CONTRIBUTIONS_QUERY,
};
use crate::pagination::{FetchOutcome, PagePayload, Paginator};
use crate::query::{path, QueryParams};

// ---------------------------------------------------------------------------
// Parameter structs
// ---------------------------------------------------------------------------

/// Simple page-based pagination parameters.
#[derive(Debug, Clone, Default)]
pub struct PageParams {
    /// `per_page` (GitHub max 100).
    pub per_page: Option<u32>,
    /// `page` (1-based).
    pub page: Option<u32>,
}

impl PageParams {
    /// Convert to query parameters.
    pub fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Parameters for `/user/repos`, `/users/{u}/repos`, `/orgs/{org}/repos`.
#[derive(Debug, Clone, Default)]
pub struct RepositoryListParams {
    /// `visibility` (`all`, `public`, `private`).
    pub visibility: Option<String>,
    /// `affiliation` (`owner,collaborator,organization_member`).
    pub affiliation: Option<String>,
    /// Repository type (`all`, `owner`, `public`, `private`, `member`).
    pub repo_type: Option<String>,
    /// Sort key.
    pub sort: Option<String>,
    /// Sort direction.
    pub direction: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl RepositoryListParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("visibility", self.visibility.as_deref());
        params = params.push_opt("affiliation", self.affiliation.as_deref());
        params = params.push_opt("type", self.repo_type.as_deref());
        params = params.push_opt("sort", self.sort.as_deref());
        params = params.push_opt("direction", self.direction.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Parameters for issue list endpoints (`/issues`, `/orgs/{org}/issues`,
/// `/repos/{owner}/{repo}/issues`).
#[derive(Debug, Clone, Default)]
pub struct IssueListParams {
    /// `filter` (`assigned`, `created`, `mentioned`, `subscribed`, `repos`, `all`).
    pub filter: Option<String>,
    /// `state` (`open`, `closed`, `all`).
    pub state: Option<String>,
    /// Comma-separated labels.
    pub labels: Option<String>,
    /// Sort key.
    pub sort: Option<String>,
    /// Sort direction.
    pub direction: Option<String>,
    /// ISO-8601 `since` timestamp.
    pub since: Option<String>,
    /// `collab` filter.
    pub collab: Option<bool>,
    /// `orgs` filter.
    pub orgs: Option<bool>,
    /// `owned` filter.
    pub owned: Option<bool>,
    /// `pulls` filter.
    pub pulls: Option<bool>,
    /// Milestone filter (repo issues).
    pub milestone: Option<String>,
    /// Assignee filter (repo issues).
    pub assignee: Option<String>,
    /// Creator filter (repo issues).
    pub creator: Option<String>,
    /// Mentioned user filter (repo issues).
    pub mentioned: Option<String>,
    /// Issue type filter (repo issues, `type` query key).
    pub issue_type: Option<String>,
    /// Issue fields filter (repo issues).
    pub issue_field_values: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl IssueListParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("filter", self.filter.as_deref());
        params = params.push_opt("state", self.state.as_deref());
        params = params.push_opt("labels", self.labels.as_deref());
        params = params.push_opt("sort", self.sort.as_deref());
        params = params.push_opt("direction", self.direction.as_deref());
        params = params.push_opt("since", self.since.as_deref());
        params = params.push_bool_opt("collab", self.collab);
        params = params.push_bool_opt("orgs", self.orgs);
        params = params.push_bool_opt("owned", self.owned);
        params = params.push_bool_opt("pulls", self.pulls);
        params = params.push_opt("milestone", self.milestone.as_deref());
        params = params.push_opt("assignee", self.assignee.as_deref());
        params = params.push_opt("creator", self.creator.as_deref());
        params = params.push_opt("mentioned", self.mentioned.as_deref());
        params = params.push_opt("type", self.issue_type.as_deref());
        params = params.push_opt("issue_field_values", self.issue_field_values.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Parameters for issue/pull comment list endpoints.
#[derive(Debug, Clone, Default)]
pub struct CommentParams {
    /// `since` timestamp.
    pub since: Option<String>,
    /// Sort key.
    pub sort: Option<String>,
    /// Sort direction.
    pub direction: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl CommentParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("since", self.since.as_deref());
        params = params.push_opt("sort", self.sort.as_deref());
        params = params.push_opt("direction", self.direction.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Parameters for issue timeline.
#[derive(Debug, Clone, Default)]
pub struct TimelineParams {
    /// Event types to exclude.
    pub exclude: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl TimelineParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("exclude", self.exclude.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Parameters for pull request lists.
#[derive(Debug, Clone, Default)]
pub struct PullListParams {
    /// `state` (`open`, `closed`, `all`).
    pub state: Option<String>,
    /// Head filter (`user:branch`).
    pub head: Option<String>,
    /// Base branch filter.
    pub base: Option<String>,
    /// Sort key.
    pub sort: Option<String>,
    /// Sort direction.
    pub direction: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl PullListParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("state", self.state.as_deref());
        params = params.push_opt("head", self.head.as_deref());
        params = params.push_opt("base", self.base.as_deref());
        params = params.push_opt("sort", self.sort.as_deref());
        params = params.push_opt("direction", self.direction.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Cursor parameters for Projects v2 fields/items.
#[derive(Debug, Clone, Default)]
pub struct CursorParams {
    /// `before` cursor.
    pub before: Option<String>,
    /// `after` cursor.
    pub after: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
}

impl CursorParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("before", self.before.as_deref());
        params = params.push_opt("after", self.after.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params
    }
}

/// Parameters for organization Projects v2 list.
#[derive(Debug, Clone, Default)]
pub struct ProjectListParams {
    /// Search query.
    pub q: Option<String>,
    /// `before` cursor.
    pub before: Option<String>,
    /// `after` cursor.
    pub after: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
}

impl ProjectListParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("q", self.q.as_deref());
        params = params.push_opt("before", self.before.as_deref());
        params = params.push_opt("after", self.after.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params
    }
}

/// Parameters for organization Projects v2 items.
#[derive(Debug, Clone, Default)]
pub struct ProjectItemParams {
    /// Search query.
    pub q: Option<String>,
    /// Field ids to return (joined with commas).
    pub fields: Vec<String>,
    /// `before` cursor.
    pub before: Option<String>,
    /// `after` cursor.
    pub after: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
}

impl ProjectItemParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push_opt("q", self.q.as_deref());
        if !self.fields.is_empty() {
            params = params.push("fields", self.fields.join(","));
        }
        params = params.push_opt("before", self.before.as_deref());
        params = params.push_opt("after", self.after.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params
    }
}

/// Parameters for `/search/issues`.
#[derive(Debug, Clone, Default)]
pub struct SearchIssuesParams {
    /// Query string. Must contain `is:issue` or `is:pull-request` for GitHub App UAT.
    pub q: String,
    /// Sort key.
    pub sort: Option<String>,
    /// Sort order (`asc`/`desc`).
    pub order: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl SearchIssuesParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push("q", self.q.clone());
        params = params.push_opt("sort", self.sort.as_deref());
        params = params.push_opt("order", self.order.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

/// Parameters for `/search/repositories`.
#[derive(Debug, Clone, Default)]
pub struct SearchRepositoriesParams {
    /// Query string.
    pub q: String,
    /// Sort key.
    pub sort: Option<String>,
    /// Sort order.
    pub order: Option<String>,
    /// Page size.
    pub per_page: Option<u32>,
    /// Page number.
    pub page: Option<u32>,
}

impl SearchRepositoriesParams {
    fn to_query(&self) -> QueryParams {
        let mut params = QueryParams::new();
        params = params.push("q", self.q.clone());
        params = params.push_opt("sort", self.sort.as_deref());
        params = params.push_opt("order", self.order.as_deref());
        params = params.push_opt("per_page", self.per_page);
        params = params.push_opt("page", self.page);
        params
    }
}

fn validate_issue_search_query(query: &str) -> Result<()> {
    if issue_search_has_required_qualifier(query) {
        Ok(())
    } else {
        Err(GitHubError::InvalidRequest {
            message: "GitHub App search requires the is:issue or is:pull-request qualifier"
                .to_string(),
        })
    }
}

/// True when the query contains a real top-level `is:issue` or
/// `is:pull-request` qualifier token. Quoted phrases and longer/embedded
/// tokens such as `is:issues`, `foo-is:issue`, or `"is:issue"` do not count.
fn issue_search_has_required_qualifier(query: &str) -> bool {
    let mut current = String::new();
    let mut in_quotes = false;
    let mut escaped = false;
    let check_token = |token: &str| {
        !token.contains('"')
            && (token.eq_ignore_ascii_case("is:issue")
                || token.eq_ignore_ascii_case("is:pull-request"))
    };
    for ch in query.chars() {
        if escaped {
            current.push(ch);
            escaped = false;
            continue;
        }
        match ch {
            '\\' if in_quotes => {
                current.push(ch);
                escaped = true;
            }
            '"' => {
                in_quotes = !in_quotes;
                current.push(ch);
            }
            c if c.is_whitespace() && !in_quotes => {
                if check_token(&current) {
                    return true;
                }
                current.clear();
            }
            _ => current.push(ch),
        }
    }
    check_token(&current)
}

// ---------------------------------------------------------------------------
// Client endpoint methods
// ---------------------------------------------------------------------------

impl GitHubClient {
    // ----- Users (A7/A8) ---------------------------------------------------

    /// `GET /user` (authenticated profile).
    pub async fn get_authenticated_user(&self) -> Result<FetchOutcome<GitHubUser>> {
        self.get_authenticated_user_cancellable(None).await
    }

    /// `GET /user` with cancellation.
    pub async fn get_authenticated_user_cancellable(
        &self,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<GitHubUser>> {
        self.get_json_cancellable("/user", &QueryParams::new(), cancel)
            .await
    }

    /// `GET /users/{username}` (public profile; works anonymously).
    pub async fn get_user(&self, username: &str) -> Result<FetchOutcome<GitHubUser>> {
        self.get_user_cancellable(username, None).await
    }

    /// `GET /users/{username}` with cancellation.
    pub async fn get_user_cancellable(
        &self,
        username: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<GitHubUser>> {
        self.get_json_cancellable(&path(&["users", username]), &QueryParams::new(), cancel)
            .await
    }

    // ----- Installations (A5/A6) -------------------------------------------

    /// Paginate `GET /user/installations`.
    pub fn paginate_user_installations(&self) -> Paginator<crate::models::InstallationsPage> {
        self.paginate("/user/installations", &QueryParams::new())
    }

    /// Single page of `GET /user/installations`.
    pub async fn list_user_installations(
        &self,
        params: &PageParams,
    ) -> Result<FetchOutcome<crate::models::InstallationsPage>> {
        self.list_user_installations_cancellable(params, None).await
    }

    /// Single page of `GET /user/installations` with cancellation.
    pub async fn list_user_installations_cancellable(
        &self,
        params: &PageParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<crate::models::InstallationsPage>> {
        self.get_json_cancellable("/user/installations", &params.to_query(), cancel)
            .await
    }

    /// Paginate `GET /user/installations/{installation_id}/repositories`.
    pub fn paginate_installation_repositories(
        &self,
        installation_id: u64,
    ) -> Paginator<InstallationRepositoriesPage> {
        let id = installation_id.to_string();
        self.paginate(
            &path(&["user", "installations", &id, "repositories"]),
            &QueryParams::new(),
        )
    }

    /// Single page of `GET /user/installations/{installation_id}/repositories`.
    pub async fn list_installation_repositories(
        &self,
        installation_id: u64,
        params: &PageParams,
    ) -> Result<FetchOutcome<InstallationRepositoriesPage>> {
        self.list_installation_repositories_cancellable(installation_id, params, None)
            .await
    }

    /// Single page of installation repositories with cancellation.
    pub async fn list_installation_repositories_cancellable(
        &self,
        installation_id: u64,
        params: &PageParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<InstallationRepositoriesPage>> {
        let id = installation_id.to_string();
        self.get_json_cancellable(
            &path(&["user", "installations", &id, "repositories"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    // ----- Repositories and events (R1-R5, E1-E3) --------------------------

    /// Paginate `GET /user/repos`.
    pub fn paginate_user_repositories(
        &self,
        params: &RepositoryListParams,
    ) -> Paginator<Vec<Repository>> {
        self.paginate("/user/repos", &params.to_query())
    }

    /// Single page of `GET /user/repos`.
    pub async fn list_user_repositories(
        &self,
        params: &RepositoryListParams,
    ) -> Result<FetchOutcome<Vec<Repository>>> {
        self.get_json("/user/repos", &params.to_query()).await
    }

    /// Paginate `GET /users/{username}/repos`.
    pub fn paginate_user_repositories_for(
        &self,
        username: &str,
        params: &RepositoryListParams,
    ) -> Paginator<Vec<Repository>> {
        self.paginate(&path(&["users", username, "repos"]), &params.to_query())
    }

    /// Single page of `GET /users/{username}/repos`.
    pub async fn list_user_repositories_for(
        &self,
        username: &str,
        params: &RepositoryListParams,
    ) -> Result<FetchOutcome<Vec<Repository>>> {
        self.get_json(&path(&["users", username, "repos"]), &params.to_query())
            .await
    }

    /// Paginate `GET /orgs/{org}/repos`.
    pub fn paginate_org_repositories(
        &self,
        org: &str,
        params: &RepositoryListParams,
    ) -> Paginator<Vec<Repository>> {
        self.paginate(&path(&["orgs", org, "repos"]), &params.to_query())
    }

    /// Single page of `GET /orgs/{org}/repos`.
    pub async fn list_org_repositories(
        &self,
        org: &str,
        params: &RepositoryListParams,
    ) -> Result<FetchOutcome<Vec<Repository>>> {
        self.get_json(&path(&["orgs", org, "repos"]), &params.to_query())
            .await
    }

    /// `GET /repos/{owner}/{repo}`.
    pub async fn get_repository(
        &self,
        owner: &str,
        repo: &str,
    ) -> Result<FetchOutcome<Repository>> {
        self.get_repository_cancellable(owner, repo, None).await
    }

    /// `GET /repos/{owner}/{repo}` with cancellation.
    pub async fn get_repository_cancellable(
        &self,
        owner: &str,
        repo: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Repository>> {
        self.get_json_cancellable(&path(&["repos", owner, repo]), &QueryParams::new(), cancel)
            .await
    }

    /// Paginate `GET /users/{username}/events`.
    pub fn paginate_user_events(
        &self,
        username: &str,
        params: &PageParams,
    ) -> Paginator<Vec<GitHubEvent>> {
        self.paginate(&path(&["users", username, "events"]), &params.to_query())
    }

    /// `GET /users/{username}/events`.
    pub async fn list_user_events(
        &self,
        username: &str,
        params: &PageParams,
    ) -> Result<FetchOutcome<Vec<GitHubEvent>>> {
        self.list_user_events_cancellable(username, params, None)
            .await
    }

    /// `GET /users/{username}/events` with cancellation.
    pub async fn list_user_events_cancellable(
        &self,
        username: &str,
        params: &PageParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<GitHubEvent>>> {
        self.get_json_cancellable(
            &path(&["users", username, "events"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// `GET /users/{username}/received_events`.
    pub async fn list_received_events(
        &self,
        username: &str,
        params: &PageParams,
    ) -> Result<FetchOutcome<Vec<GitHubEvent>>> {
        self.list_received_events_cancellable(username, params, None)
            .await
    }

    /// `GET /users/{username}/received_events` with cancellation.
    pub async fn list_received_events_cancellable(
        &self,
        username: &str,
        params: &PageParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<GitHubEvent>>> {
        self.get_json_cancellable(
            &path(&["users", username, "received_events"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// Paginate `GET /repos/{owner}/{repo}/events`.
    pub fn paginate_repo_events(
        &self,
        owner: &str,
        repo: &str,
        params: &PageParams,
    ) -> Paginator<Vec<GitHubEvent>> {
        self.paginate(&path(&["repos", owner, repo, "events"]), &params.to_query())
    }

    /// `GET /repos/{owner}/{repo}/events`.
    pub async fn list_repo_events(
        &self,
        owner: &str,
        repo: &str,
        params: &PageParams,
    ) -> Result<FetchOutcome<Vec<GitHubEvent>>> {
        self.list_repo_events_cancellable(owner, repo, params, None)
            .await
    }

    /// `GET /repos/{owner}/{repo}/events` with cancellation.
    pub async fn list_repo_events_cancellable(
        &self,
        owner: &str,
        repo: &str,
        params: &PageParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<GitHubEvent>>> {
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "events"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    // ----- Issues (I1-I8) ---------------------------------------------------

    /// Paginate `GET /issues` (returns Issues and PRs; filter by `pull_request`).
    pub fn paginate_issues(&self, params: &IssueListParams) -> Paginator<Vec<Issue>> {
        self.paginate("/issues", &params.to_query())
    }

    /// `GET /issues`.
    pub async fn list_issues(&self, params: &IssueListParams) -> Result<FetchOutcome<Vec<Issue>>> {
        self.list_issues_cancellable(params, None).await
    }

    /// `GET /issues` with cancellation.
    pub async fn list_issues_cancellable(
        &self,
        params: &IssueListParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<Issue>>> {
        self.get_json_cancellable("/issues", &params.to_query(), cancel)
            .await
    }

    /// Paginate `GET /orgs/{org}/issues`.
    pub fn paginate_org_issues(
        &self,
        org: &str,
        params: &IssueListParams,
    ) -> Paginator<Vec<Issue>> {
        self.paginate(&path(&["orgs", org, "issues"]), &params.to_query())
    }

    /// `GET /orgs/{org}/issues`.
    pub async fn list_org_issues(
        &self,
        org: &str,
        params: &IssueListParams,
    ) -> Result<FetchOutcome<Vec<Issue>>> {
        self.list_org_issues_cancellable(org, params, None).await
    }

    /// `GET /orgs/{org}/issues` with cancellation.
    pub async fn list_org_issues_cancellable(
        &self,
        org: &str,
        params: &IssueListParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<Issue>>> {
        self.get_json_cancellable(&path(&["orgs", org, "issues"]), &params.to_query(), cancel)
            .await
    }

    /// Paginate `GET /repos/{owner}/{repo}/issues`.
    pub fn paginate_repo_issues(
        &self,
        owner: &str,
        repo: &str,
        params: &IssueListParams,
    ) -> Paginator<Vec<Issue>> {
        self.paginate(&path(&["repos", owner, repo, "issues"]), &params.to_query())
    }

    /// `GET /repos/{owner}/{repo}/issues`.
    pub async fn list_repo_issues(
        &self,
        owner: &str,
        repo: &str,
        params: &IssueListParams,
    ) -> Result<FetchOutcome<Vec<Issue>>> {
        self.list_repo_issues_cancellable(owner, repo, params, None)
            .await
    }

    /// `GET /repos/{owner}/{repo}/issues` with cancellation.
    pub async fn list_repo_issues_cancellable(
        &self,
        owner: &str,
        repo: &str,
        params: &IssueListParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<Issue>>> {
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "issues"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// `GET /repos/{owner}/{repo}/issues/{issue_number}`.
    pub async fn get_issue(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
    ) -> Result<FetchOutcome<Issue>> {
        self.get_issue_cancellable(owner, repo, issue_number, None)
            .await
    }

    /// `GET /repos/{owner}/{repo}/issues/{issue_number}` with cancellation.
    pub async fn get_issue_cancellable(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Issue>> {
        let number = issue_number.to_string();
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "issues", &number]),
            &QueryParams::new(),
            cancel,
        )
        .await
    }

    /// Paginate `GET /repos/{owner}/{repo}/issues/{issue_number}/timeline`.
    pub fn paginate_issue_timeline(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &TimelineParams,
    ) -> Paginator<Vec<TimelineEvent>> {
        let number = issue_number.to_string();
        self.paginate(
            &path(&["repos", owner, repo, "issues", &number, "timeline"]),
            &params.to_query(),
        )
    }

    /// `GET /repos/{owner}/{repo}/issues/{issue_number}/timeline`.
    pub async fn list_issue_timeline(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &TimelineParams,
    ) -> Result<FetchOutcome<Vec<TimelineEvent>>> {
        self.list_issue_timeline_cancellable(owner, repo, issue_number, params, None)
            .await
    }

    /// Timeline with cancellation.
    pub async fn list_issue_timeline_cancellable(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &TimelineParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<TimelineEvent>>> {
        let number = issue_number.to_string();
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "issues", &number, "timeline"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// Paginate repo-wide issue/PR comments `GET /repos/{owner}/{repo}/issues/comments`.
    pub fn paginate_repo_issue_comments(
        &self,
        owner: &str,
        repo: &str,
        params: &CommentParams,
    ) -> Paginator<Vec<IssueComment>> {
        self.paginate(
            &path(&["repos", owner, repo, "issues", "comments"]),
            &params.to_query(),
        )
    }

    /// `GET /repos/{owner}/{repo}/issues/comments`.
    pub async fn list_repo_issue_comments(
        &self,
        owner: &str,
        repo: &str,
        params: &CommentParams,
    ) -> Result<FetchOutcome<Vec<IssueComment>>> {
        self.list_repo_issue_comments_cancellable(owner, repo, params, None)
            .await
    }

    /// Repo-wide issue comments with cancellation.
    pub async fn list_repo_issue_comments_cancellable(
        &self,
        owner: &str,
        repo: &str,
        params: &CommentParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<IssueComment>>> {
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "issues", "comments"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// Paginate `GET /repos/{owner}/{repo}/issues/{issue_number}/comments`.
    pub fn paginate_issue_comments(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &CommentParams,
    ) -> Paginator<Vec<IssueComment>> {
        let number = issue_number.to_string();
        self.paginate(
            &path(&["repos", owner, repo, "issues", &number, "comments"]),
            &CommentParams {
                since: params.since.clone(),
                sort: None,
                direction: None,
                per_page: params.per_page,
                page: params.page,
            }
            .to_query(),
        )
    }

    /// `GET /repos/{owner}/{repo}/issues/{issue_number}/comments`.
    pub async fn list_issue_comments(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &CommentParams,
    ) -> Result<FetchOutcome<Vec<IssueComment>>> {
        self.list_issue_comments_cancellable(owner, repo, issue_number, params, None)
            .await
    }

    /// Per-issue comments with cancellation.
    pub async fn list_issue_comments_cancellable(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &CommentParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<IssueComment>>> {
        let number = issue_number.to_string();
        let query = CommentParams {
            since: params.since.clone(),
            sort: None,
            direction: None,
            per_page: params.per_page,
            page: params.page,
        }
        .to_query();
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "issues", &number, "comments"]),
            &query,
            cancel,
        )
        .await
    }

    /// Paginate Issue Fields values `GET /repos/{owner}/{repo}/issues/{issue_number}/issue-field-values`.
    pub fn paginate_issue_field_values(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &PageParams,
    ) -> Paginator<Vec<IssueFieldValue>> {
        let number = issue_number.to_string();
        self.paginate(
            &path(&[
                "repos",
                owner,
                repo,
                "issues",
                &number,
                "issue-field-values",
            ]),
            &params.to_query(),
        )
    }

    /// `GET .../issue-field-values` (used only as fallback; issues already
    /// include `issue_field_values`).
    pub async fn list_issue_field_values(
        &self,
        owner: &str,
        repo: &str,
        issue_number: u64,
        params: &PageParams,
    ) -> Result<FetchOutcome<Vec<IssueFieldValue>>> {
        let number = issue_number.to_string();
        self.get_json(
            &path(&[
                "repos",
                owner,
                repo,
                "issues",
                &number,
                "issue-field-values",
            ]),
            &params.to_query(),
        )
        .await
    }

    // ----- Pull requests (P1-P5) -------------------------------------------

    /// Paginate `GET /repos/{owner}/{repo}/pulls`.
    pub fn paginate_repo_pulls(
        &self,
        owner: &str,
        repo: &str,
        params: &PullListParams,
    ) -> Paginator<Vec<PullRequest>> {
        self.paginate(&path(&["repos", owner, repo, "pulls"]), &params.to_query())
    }

    /// `GET /repos/{owner}/{repo}/pulls`.
    pub async fn list_repo_pulls(
        &self,
        owner: &str,
        repo: &str,
        params: &PullListParams,
    ) -> Result<FetchOutcome<Vec<PullRequest>>> {
        self.list_repo_pulls_cancellable(owner, repo, params, None)
            .await
    }

    /// `GET /repos/{owner}/{repo}/pulls` with cancellation.
    pub async fn list_repo_pulls_cancellable(
        &self,
        owner: &str,
        repo: &str,
        params: &PullListParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<PullRequest>>> {
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "pulls"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// `GET /repos/{owner}/{repo}/pulls/{pull_number}`.
    pub async fn get_pull(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
    ) -> Result<FetchOutcome<PullRequest>> {
        let number = pull_number.to_string();
        self.get_json(
            &path(&["repos", owner, repo, "pulls", &number]),
            &QueryParams::new(),
        )
        .await
    }

    /// Paginate `GET /repos/{owner}/{repo}/pulls/{pull_number}/reviews`.
    pub fn paginate_pull_reviews(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
        params: &PageParams,
    ) -> Paginator<Vec<PullRequestReview>> {
        let number = pull_number.to_string();
        self.paginate(
            &path(&["repos", owner, repo, "pulls", &number, "reviews"]),
            &params.to_query(),
        )
    }

    /// `GET /repos/{owner}/{repo}/pulls/{pull_number}/reviews`.
    pub async fn list_pull_reviews(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
        params: &PageParams,
    ) -> Result<FetchOutcome<Vec<PullRequestReview>>> {
        let number = pull_number.to_string();
        self.get_json(
            &path(&["repos", owner, repo, "pulls", &number, "reviews"]),
            &params.to_query(),
        )
        .await
    }

    /// `GET /repos/{owner}/{repo}/pulls/{pull_number}/requested_reviewers`.
    pub async fn get_requested_reviewers(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
    ) -> Result<FetchOutcome<RequestedReviewers>> {
        let number = pull_number.to_string();
        self.get_json(
            &path(&[
                "repos",
                owner,
                repo,
                "pulls",
                &number,
                "requested_reviewers",
            ]),
            &QueryParams::new(),
        )
        .await
    }

    /// Paginate `GET /repos/{owner}/{repo}/pulls/{pull_number}/comments`.
    pub fn paginate_pull_review_comments(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
        params: &CommentParams,
    ) -> Paginator<Vec<PullRequestComment>> {
        let number = pull_number.to_string();
        self.paginate(
            &path(&["repos", owner, repo, "pulls", &number, "comments"]),
            &params.to_query(),
        )
    }

    /// `GET /repos/{owner}/{repo}/pulls/{pull_number}/comments`.
    pub async fn list_pull_review_comments(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
        params: &CommentParams,
    ) -> Result<FetchOutcome<Vec<PullRequestComment>>> {
        self.list_pull_review_comments_cancellable(owner, repo, pull_number, params, None)
            .await
    }

    /// Pull review comments with cancellation.
    pub async fn list_pull_review_comments_cancellable(
        &self,
        owner: &str,
        repo: &str,
        pull_number: u64,
        params: &CommentParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<PullRequestComment>>> {
        let number = pull_number.to_string();
        self.get_json_cancellable(
            &path(&["repos", owner, repo, "pulls", &number, "comments"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    // ----- Organization Projects v2 (J1-J4; personal projects intentionally absent) -----

    /// Paginate `GET /orgs/{org}/projectsV2` (cursor via Link header).
    pub fn paginate_org_projects_v2(
        &self,
        org: &str,
        params: &ProjectListParams,
    ) -> Paginator<Vec<ProjectV2>> {
        self.paginate(&path(&["orgs", org, "projectsV2"]), &params.to_query())
    }

    /// `GET /orgs/{org}/projectsV2`.
    pub async fn list_org_projects_v2(
        &self,
        org: &str,
        params: &ProjectListParams,
    ) -> Result<FetchOutcome<Vec<ProjectV2>>> {
        self.list_org_projects_v2_cancellable(org, params, None)
            .await
    }

    /// `GET /orgs/{org}/projectsV2` with cancellation.
    pub async fn list_org_projects_v2_cancellable(
        &self,
        org: &str,
        params: &ProjectListParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<ProjectV2>>> {
        self.get_json_cancellable(
            &path(&["orgs", org, "projectsV2"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    /// `GET /orgs/{org}/projectsV2/{project_number}`.
    pub async fn get_org_project_v2(
        &self,
        org: &str,
        project_number: u64,
    ) -> Result<FetchOutcome<ProjectV2>> {
        let number = project_number.to_string();
        self.get_json(
            &path(&["orgs", org, "projectsV2", &number]),
            &QueryParams::new(),
        )
        .await
    }

    /// Paginate `GET /orgs/{org}/projectsV2/{project_number}/fields`.
    pub fn paginate_org_project_v2_fields(
        &self,
        org: &str,
        project_number: u64,
        params: &CursorParams,
    ) -> Paginator<Vec<ProjectV2Field>> {
        let number = project_number.to_string();
        self.paginate(
            &path(&["orgs", org, "projectsV2", &number, "fields"]),
            &params.to_query(),
        )
    }

    /// `GET /orgs/{org}/projectsV2/{project_number}/fields`.
    pub async fn list_org_project_v2_fields(
        &self,
        org: &str,
        project_number: u64,
        params: &CursorParams,
    ) -> Result<FetchOutcome<Vec<ProjectV2Field>>> {
        let number = project_number.to_string();
        self.get_json(
            &path(&["orgs", org, "projectsV2", &number, "fields"]),
            &params.to_query(),
        )
        .await
    }

    /// Paginate `GET /orgs/{org}/projectsV2/{project_number}/items`.
    pub fn paginate_org_project_v2_items(
        &self,
        org: &str,
        project_number: u64,
        params: &ProjectItemParams,
    ) -> Paginator<Vec<ProjectV2Item>> {
        let number = project_number.to_string();
        self.paginate(
            &path(&["orgs", org, "projectsV2", &number, "items"]),
            &params.to_query(),
        )
    }

    /// `GET /orgs/{org}/projectsV2/{project_number}/items`.
    pub async fn list_org_project_v2_items(
        &self,
        org: &str,
        project_number: u64,
        params: &ProjectItemParams,
    ) -> Result<FetchOutcome<Vec<ProjectV2Item>>> {
        self.list_org_project_v2_items_cancellable(org, project_number, params, None)
            .await
    }

    /// `GET /orgs/{org}/projectsV2/{project_number}/items` with cancellation.
    pub async fn list_org_project_v2_items_cancellable(
        &self,
        org: &str,
        project_number: u64,
        params: &ProjectItemParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<Vec<ProjectV2Item>>> {
        let number = project_number.to_string();
        self.get_json_cancellable(
            &path(&["orgs", org, "projectsV2", &number, "items"]),
            &params.to_query(),
            cancel,
        )
        .await
    }

    // ----- Search (E5/E6) ---------------------------------------------------

    /// Paginate `GET /search/issues`. Requires `is:issue` or `is:pull-request`.
    pub fn paginate_search_issues(
        &self,
        params: &SearchIssuesParams,
    ) -> Result<Paginator<SearchResult<Issue>>> {
        validate_issue_search_query(&params.q)?;
        Ok(self.paginate("/search/issues", &params.to_query()))
    }

    /// `GET /search/issues`.
    pub async fn search_issues(
        &self,
        params: &SearchIssuesParams,
    ) -> Result<FetchOutcome<SearchResult<Issue>>> {
        validate_issue_search_query(&params.q)?;
        self.get_json("/search/issues", &params.to_query()).await
    }

    /// `GET /search/issues` with cancellation.
    pub async fn search_issues_cancellable(
        &self,
        params: &SearchIssuesParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<SearchResult<Issue>>> {
        validate_issue_search_query(&params.q)?;
        self.get_json_cancellable("/search/issues", &params.to_query(), cancel)
            .await
    }

    /// Paginate `GET /search/repositories`.
    pub fn paginate_search_repositories(
        &self,
        params: &SearchRepositoriesParams,
    ) -> Paginator<SearchResult<Repository>> {
        self.paginate("/search/repositories", &params.to_query())
    }

    /// `GET /search/repositories`.
    pub async fn search_repositories(
        &self,
        params: &SearchRepositoriesParams,
    ) -> Result<FetchOutcome<SearchResult<Repository>>> {
        self.get_json("/search/repositories", &params.to_query())
            .await
    }

    /// `GET /search/repositories` with cancellation.
    pub async fn search_repositories_cancellable(
        &self,
        params: &SearchRepositoriesParams,
        cancel: Option<&CancellationToken>,
    ) -> Result<FetchOutcome<SearchResult<Repository>>> {
        self.get_json_cancellable("/search/repositories", &params.to_query(), cancel)
            .await
    }

    // ----- Rate limit (A9) --------------------------------------------------

    /// `GET /rate_limit`. Auxiliary; response headers remain authoritative.
    pub async fn get_rate_limit(&self) -> Result<FetchOutcome<RateLimitOverview>> {
        self.get_json("/rate_limit", &QueryParams::new()).await
    }

    // ----- Releases (X3; #25) ----------------------------------------------

    /// `GET /repos/{owner}/{repo}/releases/latest` (public read allowed).
    pub async fn get_latest_release(
        &self,
        owner: &str,
        repo: &str,
    ) -> Result<FetchOutcome<Release>> {
        self.get_json(
            &path(&["repos", owner, repo, "releases", "latest"]),
            &QueryParams::new(),
        )
        .await
    }

    // ----- GraphQL contributions (E4 / C-ACT-02) ---------------------------

    /// Fetch the contribution calendar via read-only GraphQL.
    ///
    /// GraphQL has no documented ETag/304; cache by TTL at the caller (#15/#18).
    pub async fn fetch_contributions(
        &self,
        from: &str,
        to: &str,
    ) -> Result<GraphQlOutcome<ContributionsData>> {
        self.fetch_contributions_cancellable(from, to, None).await
    }

    /// Fetch contributions with cancellation.
    pub async fn fetch_contributions_cancellable(
        &self,
        from: &str,
        to: &str,
        cancel: Option<&CancellationToken>,
    ) -> Result<GraphQlOutcome<ContributionsData>> {
        let variables = ContributionQueryVariables {
            from: from.to_string(),
            to: to.to_string(),
        };
        self.graphql_query_cancellable(CONTRIBUTIONS_QUERY, variables, cancel)
            .await
    }
}

/// Ensure wrappers implementing `PagePayload` are usable in paginators.
#[allow(dead_code)]
fn _assert_page_payload<T: PagePayload>() {}

#[cfg(test)]
mod tests {
    use super::validate_issue_search_query;
    use crate::error::ErrorKind;

    #[test]
    fn validates_real_issue_search_qualifier_tokens() {
        for valid in [
            "is:issue",
            "is:issue is:open",
            "IS:PULL-REQUEST repo:octo/hello",
            "mentions:octocat is:issue",
            "  is:pull-request   label:\"bug fix\" ",
        ] {
            assert!(
                validate_issue_search_query(valid).is_ok(),
                "expected valid search query: {valid}"
            );
        }
        for invalid in [
            "",
            "assignee:octocat",
            "is:issues",
            "is:pull-requested",
            "foo-is:issue",
            "notis:issue",
            "is:issue2",
            "\"is:issue\"",
            "body:\"is:issue\"",
            "foo\" is:issue",
            "is:issue,",
        ] {
            let error = validate_issue_search_query(invalid).unwrap_err();
            assert_eq!(
                error.kind(),
                ErrorKind::InvalidRequest,
                "expected invalid search query: {invalid}"
            );
        }
    }
}

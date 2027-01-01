use std::time::{Duration, SystemTime};

use github_api_client::{
    ClientConfig, FetchOutcome, GitHubClient, GitHubError, GraphQlOutcome, IssueListParams,
    PageParams, ProjectListParams, RepositoryListParams, ResponseMeta,
};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

use crate::category::SyncCategory;
use crate::executor::{
    CategorySyncResult, ExecutorRateLimitBlocks, SyncData, SyncExecutor, SyncFuture, SyncRequest,
};

/// Minimal configuration for the default read-only GitHub executor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitHubSyncConfig {
    /// Authenticated user's login (needed for `/users/{username}/events`).
    pub login: String,
    /// Organizations whose Projects v2 boards are synchronized.
    pub organizations: Vec<String>,
    /// Lookback window for GraphQL contributions in days.
    pub contributions_lookback_days: i64,
}

impl GitHubSyncConfig {
    /// Create a config for the given login (no organizations, 365-day
    /// contributions window).
    pub fn new(login: impl Into<String>) -> Self {
        Self {
            login: login.into(),
            organizations: Vec::new(),
            contributions_lookback_days: 365,
        }
    }

    /// Set organizations whose Projects v2 are synchronized.
    pub fn with_organizations(mut self, organizations: Vec<String>) -> Self {
        self.organizations = organizations;
        self
    }

    /// Set the GraphQL contributions lookback window in days (minimum 1).
    pub fn with_contributions_lookback_days(mut self, days: i64) -> Self {
        self.contributions_lookback_days = days.max(1);
        self
    }
}

/// Default executor backed by the #14 `GitHubClient`.
///
/// Only read-only endpoints from `docs/api/ENDPOINTS.md` are used; search and
/// Notifications endpoints are never requested. ETag/304, rate limits,
/// Retry-After and bounded retries remain handled by the client; this executor
/// translates fetch outcomes into scheduler payloads.
#[derive(Debug, Clone)]
pub struct GitHubSyncExecutor {
    client: GitHubClient,
    config: GitHubSyncConfig,
}

impl GitHubSyncExecutor {
    /// Wrap an already configured API client and executor config.
    pub fn new(client: GitHubClient, config: GitHubSyncConfig) -> Self {
        Self { client, config }
    }

    /// Borrow the underlying #14 client.
    pub fn client(&self) -> &GitHubClient {
        &self.client
    }

    /// Borrow the executor configuration.
    pub fn config(&self) -> &GitHubSyncConfig {
        &self.config
    }

    async fn fetch_tasks(
        &self,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        let params = IssueListParams {
            filter: Some("all".to_string()),
            state: Some("open".to_string()),
            per_page: Some(100),
            ..IssueListParams::default()
        };
        let outcome = self
            .client
            .list_issues_cancellable(&params, Some(request.cancel))
            .await?;
        match outcome {
            FetchOutcome::Modified { data, meta } => Ok(with_meta(
                CategorySyncResult::modified(SyncData::Tasks { issues: data }),
                &meta,
            )),
            FetchOutcome::NotModified { meta } => {
                Ok(with_meta(CategorySyncResult::not_modified(), &meta))
            }
        }
    }

    async fn fetch_events(
        &self,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        let login = self.config.login.trim();
        if login.is_empty() {
            return Err(GitHubError::InvalidRequest {
                message: "configured username is required for events sync".to_string(),
            });
        }
        let params = PageParams {
            per_page: Some(100),
            page: None,
        };
        let outcome = self
            .client
            .list_user_events_cancellable(login, &params, Some(request.cancel))
            .await?;
        match outcome {
            FetchOutcome::Modified { data, meta } => Ok(with_meta(
                CategorySyncResult::modified(SyncData::Events { events: data }),
                &meta,
            )),
            FetchOutcome::NotModified { meta } => {
                Ok(with_meta(CategorySyncResult::not_modified(), &meta))
            }
        }
    }

    async fn fetch_repositories(
        &self,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        let profile_outcome = self
            .client
            .get_authenticated_user_cancellable(Some(request.cancel))
            .await?;
        let (profile_data, profile_meta) = match profile_outcome {
            FetchOutcome::Modified { data, meta } => (Some(data), meta),
            FetchOutcome::NotModified { meta } => (None, meta),
        };

        // Only the first page (10 repositories) is synchronized; later pages
        // are lazy-loaded by the UI/domain layer.
        let repositories_outcome = self
            .client
            .paginate_user_repositories(&RepositoryListParams {
                per_page: Some(10),
                ..RepositoryListParams::default()
            })
            .next_page_cancellable(Some(request.cancel))
            .await?;
        let (repositories_data, repositories_meta) = match repositories_outcome {
            Some(FetchOutcome::Modified { data, meta }) => (Some(data), Some(meta)),
            Some(FetchOutcome::NotModified { meta }) => (None, Some(meta)),
            None => (None, None),
        };

        let changed = profile_data.is_some() || repositories_data.is_some();
        let items = usize::from(profile_data.is_some())
            + repositories_data.as_ref().map(Vec::len).unwrap_or(0);
        let data = if changed {
            Some(SyncData::Repositories {
                profile: profile_data.map(Box::new),
                repositories: repositories_data,
            })
        } else {
            None
        };
        let poll_interval = [
            profile_meta.poll_interval,
            repositories_meta
                .as_ref()
                .and_then(|meta| meta.poll_interval),
        ]
        .into_iter()
        .flatten()
        .max();
        let etag = repositories_meta
            .as_ref()
            .and_then(|meta| meta.etag.clone())
            .or_else(|| profile_meta.etag.clone());
        Ok(CategorySyncResult {
            changed,
            data,
            items,
            poll_interval,
            etag,
        })
    }

    async fn fetch_projects(
        &self,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        if self.config.organizations.is_empty() {
            return Ok(CategorySyncResult::not_modified());
        }
        let params = ProjectListParams {
            per_page: Some(100),
            ..ProjectListParams::default()
        };
        let mut projects = Vec::new();
        let mut changed = false;
        let mut poll_interval: Option<Duration> = None;
        let mut etag: Option<String> = None;
        for organization in &self.config.organizations {
            let outcome = self
                .client
                .list_org_projects_v2_cancellable(organization, &params, Some(request.cancel))
                .await?;
            match outcome {
                FetchOutcome::Modified { data, meta } => {
                    changed = true;
                    projects.extend(data);
                    merge_meta(&meta, &mut poll_interval, &mut etag);
                }
                FetchOutcome::NotModified { meta } => {
                    merge_meta(&meta, &mut poll_interval, &mut etag);
                }
            }
        }
        let items = projects.len();
        Ok(CategorySyncResult {
            changed,
            data: changed.then_some(SyncData::Projects { projects }),
            items: if changed { items } else { 0 },
            poll_interval,
            etag,
        })
    }

    async fn fetch_contributions(
        &self,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        let to = OffsetDateTime::from(request.now);
        let from = to - time::Duration::days(self.config.contributions_lookback_days);
        let from_text = from
            .format(&Rfc3339)
            .map_err(|_| GitHubError::InvalidRequest {
                message: "failed to format contributions range start".to_string(),
            })?;
        let to_text = to
            .format(&Rfc3339)
            .map_err(|_| GitHubError::InvalidRequest {
                message: "failed to format contributions range end".to_string(),
            })?;
        let outcome = self
            .client
            .fetch_contributions_cancellable(&from_text, &to_text, Some(request.cancel))
            .await?;
        match outcome {
            GraphQlOutcome::Complete { data, .. } => {
                Ok(CategorySyncResult::modified(SyncData::Contributions {
                    data: Box::new(data),
                }))
            }
            GraphQlOutcome::Partial { errors, .. } => {
                let message = if errors.is_empty() {
                    "GraphQL partial response".to_string()
                } else {
                    errors
                        .iter()
                        .map(|error| error.message.clone())
                        .collect::<Vec<_>>()
                        .join("; ")
                };
                Err(GitHubError::GraphQl {
                    partial: true,
                    errors,
                    message,
                })
            }
        }
    }
}

impl SyncExecutor for GitHubSyncExecutor {
    fn fetch<'a>(&'a self, request: SyncRequest<'a>) -> SyncFuture<'a> {
        Box::pin(async move {
            if request.cancel.is_cancelled() {
                return Err(GitHubError::Cancelled);
            }
            match request.category {
                SyncCategory::Tasks => self.fetch_tasks(&request).await,
                SyncCategory::Events => self.fetch_events(&request).await,
                SyncCategory::Repositories => self.fetch_repositories(&request).await,
                SyncCategory::Projects => self.fetch_projects(&request).await,
                SyncCategory::Contributions => self.fetch_contributions(&request).await,
            }
        })
    }

    fn rate_limit_blocks(
        &self,
        category: SyncCategory,
        now: SystemTime,
    ) -> ExecutorRateLimitBlocks {
        let tracker = self.client.rate_limiter();
        let resource = match category {
            SyncCategory::Contributions => "graphql",
            _ => "core",
        };
        let global_until = tracker.global_blocked_until().filter(|until| *until > now);
        let category_until = tracker
            .blocked_until(resource, now)
            .filter(|until| *until > now);
        ExecutorRateLimitBlocks {
            global_until,
            category_until,
        }
    }

    fn cancel_all(&self) {
        self.client.cancel_all();
    }
}

fn with_meta(mut result: CategorySyncResult, meta: &ResponseMeta) -> CategorySyncResult {
    result.poll_interval = meta.poll_interval;
    result.etag = meta.etag.clone();
    result
}

fn merge_meta(
    meta: &ResponseMeta,
    poll_interval: &mut Option<Duration>,
    etag: &mut Option<String>,
) {
    if let Some(poll) = meta.poll_interval {
        *poll_interval = Some(poll_interval.map_or(poll, |existing| existing.max(poll)));
    }
    if etag.is_none() {
        *etag = meta.etag.clone();
    }
}

/// Create a default `ClientConfig` helper for runtime adapters without
/// duplicating #14 defaults (kept public for documentation/examples).
impl GitHubSyncExecutor {
    /// Recommended #14 client configuration for the scheduler (defaults plus
    /// conditional requests enabled).
    pub fn recommended_client_config() -> ClientConfig {
        ClientConfig::default()
    }
}

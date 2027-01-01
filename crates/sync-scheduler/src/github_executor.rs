use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use github_api_client::{
    ClientConfig, FetchOutcome, GitHubClient, GitHubError, GraphQlOutcome, IssueListParams,
    PageParams, ProjectListParams, ProjectV2, RepositoryListParams, ResponseMeta, ValidatorEntry,
    ValidatorStore,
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
#[derive(Clone)]
pub struct GitHubSyncExecutor {
    client: GitHubClient,
    config: GitHubSyncConfig,
    pending: Arc<Mutex<HashMap<SyncCategory, PendingMetadata>>>,
    committed_projects: Arc<Mutex<HashMap<String, Vec<ProjectV2>>>>,
}

impl fmt::Debug for GitHubSyncExecutor {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("GitHubSyncExecutor")
            .field("client", &self.client)
            .field("config", &self.config)
            .finish_non_exhaustive()
    }
}

struct PendingMetadata {
    validators: ValidatorStage,
    projects_by_org: Option<HashMap<String, Vec<ProjectV2>>>,
}

struct ValidatorStageState {
    base: Arc<dyn ValidatorStore>,
    pending: Mutex<HashMap<String, Option<ValidatorEntry>>>,
}

/// Validator store wrapper that buffers writes until the scheduler's atomic
/// cache commit succeeds. Reads always use the last committed store so a
/// staged 2xx ETag can never produce a later 304 before the payload is cached.
struct StagedValidatorStore {
    state: Arc<ValidatorStageState>,
}

impl StagedValidatorStore {
    fn new(base: Arc<dyn ValidatorStore>) -> (Arc<Self>, ValidatorStage) {
        let state = Arc::new(ValidatorStageState {
            base,
            pending: Mutex::new(HashMap::new()),
        });
        (
            Arc::new(Self {
                state: Arc::clone(&state),
            }),
            ValidatorStage { state },
        )
    }
}

impl ValidatorStore for StagedValidatorStore {
    fn get(&self, key: &str) -> Option<ValidatorEntry> {
        self.state.base.get(key)
    }

    fn put(&self, key: &str, entry: ValidatorEntry) {
        let value = if entry.has_data() { Some(entry) } else { None };
        lock_mutex(&self.state.pending).insert(key.to_string(), value);
    }

    fn remove(&self, key: &str) {
        lock_mutex(&self.state.pending).insert(key.to_string(), None);
    }
}

struct ValidatorStage {
    state: Arc<ValidatorStageState>,
}

impl ValidatorStage {
    fn commit(self) {
        let pending = {
            let mut guard = lock_mutex(&self.state.pending);
            std::mem::take(&mut *guard)
        };
        for (key, entry) in pending {
            match entry {
                Some(entry) => self.state.base.put(&key, entry),
                None => self.state.base.remove(&key),
            }
        }
    }
}

/// Validator view that never sends conditional headers but still stages any
/// validators returned by the response. Used only as a fallback when a 304
/// arrives for an organization whose committed Projects snapshot is missing.
struct FreshReadValidatorStore {
    staging: Arc<StagedValidatorStore>,
}

impl ValidatorStore for FreshReadValidatorStore {
    fn get(&self, _key: &str) -> Option<ValidatorEntry> {
        None
    }

    fn put(&self, key: &str, entry: ValidatorEntry) {
        self.staging.put(key, entry);
    }

    fn remove(&self, key: &str) {
        self.staging.remove(key);
    }
}

impl GitHubSyncExecutor {
    /// Wrap an already configured API client and executor config.
    pub fn new(client: GitHubClient, config: GitHubSyncConfig) -> Self {
        Self {
            client,
            config,
            pending: Arc::new(Mutex::new(HashMap::new())),
            committed_projects: Arc::new(Mutex::new(HashMap::new())),
        }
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
        client: &GitHubClient,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        let params = IssueListParams {
            filter: Some("all".to_string()),
            state: Some("open".to_string()),
            per_page: Some(100),
            ..IssueListParams::default()
        };
        let outcome = client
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
        client: &GitHubClient,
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
        let outcome = client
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
        client: &GitHubClient,
        request: &SyncRequest<'_>,
    ) -> Result<CategorySyncResult, GitHubError> {
        let profile_outcome = client
            .get_authenticated_user_cancellable(Some(request.cancel))
            .await?;
        let (profile_data, profile_meta) = match profile_outcome {
            FetchOutcome::Modified { data, meta } => (Some(data), meta),
            FetchOutcome::NotModified { meta } => (None, meta),
        };

        // Only the first page (10 repositories) is synchronized; later pages
        // are lazy-loaded by the UI/domain layer.
        let repositories_outcome = client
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
        client: &GitHubClient,
        fresh_client: &GitHubClient,
        request: &SyncRequest<'_>,
    ) -> Result<(CategorySyncResult, Option<HashMap<String, Vec<ProjectV2>>>), GitHubError> {
        if self.config.organizations.is_empty() {
            return Ok((CategorySyncResult::not_modified(), None));
        }
        let params = ProjectListParams {
            per_page: Some(100),
            ..ProjectListParams::default()
        };
        let cached_projects = lock_mutex(&self.committed_projects).clone();
        let mut modified_by_org: HashMap<String, Vec<ProjectV2>> = HashMap::new();
        let mut changed = false;
        let mut poll_interval: Option<Duration> = None;
        let mut etag: Option<String> = None;
        for organization in &self.config.organizations {
            let outcome = client
                .list_org_projects_v2_cancellable(organization, &params, Some(request.cancel))
                .await?;
            match outcome {
                FetchOutcome::Modified { data, meta } => {
                    changed = true;
                    modified_by_org.insert(organization.clone(), data);
                    merge_meta(&meta, &mut poll_interval, &mut etag);
                }
                FetchOutcome::NotModified { meta } => {
                    merge_meta(&meta, &mut poll_interval, &mut etag);
                }
            }
        }
        if !changed {
            return Ok((
                CategorySyncResult {
                    changed: false,
                    data: None,
                    items: 0,
                    poll_interval,
                    etag,
                },
                None,
            ));
        }

        // A mixed 200/304 response must still produce the full category
        // snapshot. Unchanged organizations come from the last committed
        // snapshot (or an explicit unconditional refetch when no in-memory
        // snapshot is available), never from a partial 200-only list.
        let mut projects = Vec::new();
        let mut snapshot = HashMap::new();
        for organization in &self.config.organizations {
            let data = if let Some(data) = modified_by_org.remove(organization) {
                data
            } else if let Some(cached) = cached_projects.get(organization) {
                cached.clone()
            } else {
                match fresh_client
                    .list_org_projects_v2_cancellable(organization, &params, Some(request.cancel))
                    .await?
                {
                    FetchOutcome::Modified { data, meta } => {
                        merge_meta(&meta, &mut poll_interval, &mut etag);
                        data
                    }
                    FetchOutcome::NotModified { .. } => {
                        return Err(GitHubError::InvalidResponse {
                            endpoint: format!("GET /orgs/{organization}/projectsV2"),
                            message: "organization projects were not modified but no committed \
                                      snapshot is available"
                                .to_string(),
                        });
                    }
                }
            };
            snapshot.insert(organization.clone(), data.clone());
            projects.extend(data);
        }
        let items = projects.len();
        Ok((
            CategorySyncResult {
                changed: true,
                data: Some(SyncData::Projects { projects }),
                items,
                poll_interval,
                etag,
            },
            Some(snapshot),
        ))
    }

    async fn fetch_contributions(
        &self,
        client: &GitHubClient,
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
        let outcome = client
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
            let (staged, stage) = StagedValidatorStore::new(self.client.validators());
            let client = self.client.with_validator_store(staged.clone());
            let mut projects_by_org = None;
            let result = match request.category {
                SyncCategory::Tasks => self.fetch_tasks(&client, &request).await?,
                SyncCategory::Events => self.fetch_events(&client, &request).await?,
                SyncCategory::Repositories => self.fetch_repositories(&client, &request).await?,
                SyncCategory::Projects => {
                    let fresh_client =
                        self.client
                            .with_validator_store(Arc::new(FreshReadValidatorStore {
                                staging: Arc::clone(&staged),
                            }));
                    let (result, projects) = self
                        .fetch_projects(&client, &fresh_client, &request)
                        .await?;
                    projects_by_org = projects;
                    result
                }
                SyncCategory::Contributions => self.fetch_contributions(&client, &request).await?,
            };
            lock_mutex(&self.pending).insert(
                request.category,
                PendingMetadata {
                    validators: stage,
                    projects_by_org,
                },
            );
            Ok(result)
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

    fn on_cache_commit(&self, category: SyncCategory, committed: bool) {
        let pending = lock_mutex(&self.pending).remove(&category);
        if let Some(pending) = pending {
            if committed {
                pending.validators.commit();
                if let Some(projects) = pending.projects_by_org {
                    *lock_mutex(&self.committed_projects) = projects;
                }
            }
        }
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

fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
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

use std::future::Future;
use std::pin::Pin;
use std::time::{Duration, SystemTime};

use github_api_client::{
    ContributionsData, GitHubError, GitHubEvent, GitHubUser, Issue, ProjectV2, Repository,
};
use tokio_util::sync::CancellationToken;

use crate::category::SyncCategory;

/// Why a category run was started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyncTrigger {
    /// Scheduled background cycle.
    Automatic,
    /// Explicit user "Refresh now" action.
    Manual,
}

/// Active pauses reported by the executor's shared rate-limit tracker.
///
/// Returned by [`SyncExecutor::rate_limit_blocks`] so the scheduler can avoid
/// issuing requests while the #14 client is globally or resource-blocked.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ExecutorRateLimitBlocks {
    /// Account-wide pause (secondary limit / `Retry-After`).
    pub global_until: Option<SystemTime>,
    /// Pause for the resource used by this category (primary quota reset).
    pub category_until: Option<SystemTime>,
}

/// One category sync request passed to an executor.
pub struct SyncRequest<'a> {
    /// Active account id (cache/account scope).
    pub account_id: i64,
    /// Category to synchronize.
    pub category: SyncCategory,
    /// Trigger for this run.
    pub trigger: SyncTrigger,
    /// Scheduler clock at the start of the attempt.
    pub now: SystemTime,
    /// Cancellation token for shutdown.
    pub cancel: &'a CancellationToken,
}

/// Boxed future returned by [`SyncExecutor::fetch`].
pub type SyncFuture<'a> =
    Pin<Box<dyn Future<Output = Result<CategorySyncResult, GitHubError>> + Send + 'a>>;

/// Executes one category sync (typically via the #14 `GitHubClient`).
///
/// Implementations must be read-only and must honor `request.cancel`.
pub trait SyncExecutor: Send + Sync {
    /// Fetch one category and return either modified data or a 304-style
    /// not-modified result.
    fn fetch<'a>(&'a self, request: SyncRequest<'a>) -> SyncFuture<'a>;

    /// Current pauses from the shared rate-limit tracker.
    fn rate_limit_blocks(
        &self,
        _category: SyncCategory,
        _now: SystemTime,
    ) -> ExecutorRateLimitBlocks {
        ExecutorRateLimitBlocks::default()
    }

    /// Cancel all in-flight and future requests (application shutdown).
    fn cancel_all(&self) {}

    /// Notify the executor that the scheduler's atomic cache commit for
    /// `category` finished.
    ///
    /// Executors that defer metadata persistence (for example ETag validators)
    /// must only publish it when `committed` is true and discard it otherwise,
    /// so a 2xx payload can never be hidden by a later 304 after a failed
    /// cache write.
    fn on_cache_commit(&self, _category: SyncCategory, _committed: bool) {}
}

/// Typed data produced by a category sync, reusing #14 DTOs.
#[derive(Debug, Clone)]
pub enum SyncData {
    /// Issues returned by `/issues` (includes PR markers filtered by domain #17).
    Tasks {
        /// Fetched issues.
        issues: Vec<Issue>,
    },
    /// Events for the Activity feed.
    Events {
        /// Fetched events.
        events: Vec<GitHubEvent>,
    },
    /// Profile and/or repository page; each part is `Some` only when modified.
    Repositories {
        /// Modified authenticated profile.
        profile: Option<Box<GitHubUser>>,
        /// Modified repository page.
        repositories: Option<Vec<Repository>>,
    },
    /// Organization Projects v2.
    Projects {
        /// Fetched projects.
        projects: Vec<ProjectV2>,
    },
    /// GraphQL contributions (no ETag/304; always written on complete success).
    Contributions {
        /// Complete contributions data.
        data: Box<ContributionsData>,
    },
}

impl SyncData {
    /// Category this payload belongs to.
    pub fn category(&self) -> SyncCategory {
        match self {
            Self::Tasks { .. } => SyncCategory::Tasks,
            Self::Events { .. } => SyncCategory::Events,
            Self::Repositories { .. } => SyncCategory::Repositories,
            Self::Projects { .. } => SyncCategory::Projects,
            Self::Contributions { .. } => SyncCategory::Contributions,
        }
    }

    /// Number of logical items represented by the payload.
    pub fn items_count(&self) -> usize {
        match self {
            Self::Tasks { issues } => issues.len(),
            Self::Events { events } => events.len(),
            Self::Repositories {
                profile,
                repositories,
            } => usize::from(profile.is_some()) + repositories.as_ref().map(Vec::len).unwrap_or(0),
            Self::Projects { projects } => projects.len(),
            Self::Contributions { data } => usize::try_from(
                data.viewer
                    .contributions_collection
                    .contribution_calendar
                    .total_contributions,
            )
            .unwrap_or(usize::MAX),
        }
    }
}

/// Result of one category fetch.
#[derive(Debug, Clone)]
pub struct CategorySyncResult {
    /// True for modified (2xx with data), false for 304/not modified.
    pub changed: bool,
    /// Payload to cache when `changed` is true; `None` for 304.
    pub data: Option<SyncData>,
    /// Number of items written (0 for 304).
    pub items: usize,
    /// `X-Poll-Interval` from the response, when present.
    pub poll_interval: Option<Duration>,
    /// `ETag` from the response, when present.
    pub etag: Option<String>,
}

impl CategorySyncResult {
    /// Successful modified response with data.
    pub fn modified(data: SyncData) -> Self {
        let items = data.items_count();
        Self {
            changed: true,
            data: Some(data),
            items,
            poll_interval: None,
            etag: None,
        }
    }

    /// 304/not-modified response; cached data must be preserved.
    pub fn not_modified() -> Self {
        Self {
            changed: false,
            data: None,
            items: 0,
            poll_interval: None,
            etag: None,
        }
    }

    /// Override the item count (used by tests/adapters).
    pub fn with_items(mut self, items: usize) -> Self {
        self.items = items;
        self
    }

    /// Attach `X-Poll-Interval`.
    pub fn with_poll_interval(mut self, poll_interval: Duration) -> Self {
        self.poll_interval = Some(poll_interval);
        self
    }

    /// Attach an ETag value.
    pub fn with_etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }
}

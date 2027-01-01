use std::fmt;
use std::time::{Duration, SystemTime};

use crate::category::SyncCategory;
use crate::error::SyncErrorInfo;
use crate::executor::SyncData;

/// Local cache port error.
///
/// Adapters over the #15 SQLite cache map `CacheError` into this safe message
/// (without secrets or local user paths).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncCacheError {
    /// Redacted diagnostic message.
    pub message: String,
}

impl SyncCacheError {
    /// Create a cache error from a safe message.
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
        }
    }
}

impl fmt::Display for SyncCacheError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for SyncCacheError {}

/// Atomic cache update for one successful category sync.
///
/// One `commit` call corresponds to one transaction in the #15 cache:
/// `data.is_some()` replaces the category payload and updates success
/// metadata (`record_sync_success` semantics, including `etag`/`items`);
/// `data.is_none()` (304 Not Modified) only updates sync metadata.
#[derive(Debug, Clone)]
pub struct CacheUpdate {
    /// Account scope.
    pub account_id: i64,
    /// Synchronized category.
    pub category: SyncCategory,
    /// Wall-clock completion time.
    pub synced_at: SystemTime,
    /// Modified payload to replace atomically; `None` for 304.
    pub data: Option<SyncData>,
    /// Number of items in the payload.
    pub items: usize,
    /// ETag metadata from the response, when present.
    pub etag: Option<String>,
    /// `X-Poll-Interval` metadata, when present.
    pub poll_interval: Option<Duration>,
}

impl CacheUpdate {
    /// Stable cache resource key (`sync_metadata.resource`).
    pub fn resource(&self) -> &'static str {
        self.category.resource()
    }
}

/// Failure metadata persisted without touching cached rows.
///
/// Mirrors #15 `record_sync_failure`: cached content, `last_succeeded_at` and
/// validators stay intact; only error status metadata is recorded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CacheFailure {
    /// Account scope.
    pub account_id: i64,
    /// Failed category.
    pub category: SyncCategory,
    /// Wall-clock failure time.
    pub failed_at: SystemTime,
    /// Redacted error details.
    pub error: SyncErrorInfo,
}

impl CacheFailure {
    /// Stable cache resource key (`sync_metadata.resource`).
    pub fn resource(&self) -> &'static str {
        self.category.resource()
    }
}

/// Local cache port implemented by the runtime shell over the #15 SQLite
/// cache (no duplicate SQLite implementation in this crate).
///
/// Implementations must be transactional: a failed `commit` must leave the
/// previous complete category data and sync metadata untouched.
pub trait SyncCache: Send + Sync {
    /// Atomically apply a successful sync (data replacement and metadata, or
    /// metadata-only on 304).
    fn commit(&self, update: &CacheUpdate) -> Result<(), SyncCacheError>;

    /// Record a failed sync without modifying cached data.
    fn record_failure(&self, failure: &CacheFailure) -> Result<(), SyncCacheError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cache_errors_display_without_extra_data() {
        let error = SyncCacheError::new("atomic transaction failed");
        assert_eq!(error.to_string(), "atomic transaction failed");
    }

    #[test]
    fn resources_match_categories() {
        let update = CacheUpdate {
            account_id: 42,
            category: SyncCategory::Tasks,
            synced_at: SystemTime::UNIX_EPOCH,
            data: None,
            items: 0,
            etag: None,
            poll_interval: None,
        };
        assert_eq!(update.resource(), "issues");
        assert_eq!(update.category.resource(), "issues");
    }
}

use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::category::SyncCategory;
use crate::error::{
    duration_to_millis, format_timestamp, format_timestamp_opt, SyncErrorInfo, SyncErrorKind,
};
use crate::executor::SyncTrigger;
use crate::interval::SyncInterval;

/// Why a category run was skipped before issuing a request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkipReason {
    /// Category schedule/backoff has not elapsed yet.
    NotDue,
    /// Background polling disabled for this category (contributions closed).
    Disabled,
    /// Server `X-Poll-Interval` floor is still active.
    PollInterval,
    /// Another run for this category is already in flight.
    InFlight,
    /// Scheduler is shutting down.
    Shutdown,
}

/// Result summary for one category run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunStatus {
    /// 2xx with cache update committed atomically.
    Modified {
        /// Number of items committed.
        items: usize,
    },
    /// 304 Not Modified; cached data preserved.
    NotModified,
    /// Sync or cache write failed; previous cache preserved.
    Failed,
    /// Cancelled by shutdown; state/cache preserved.
    Cancelled,
    /// Skipped because a rate-limit pause is active.
    RateLimited {
        /// Instant when requests may resume, when known.
        retry_at: Option<SystemTime>,
    },
    /// Skipped before issuing a request.
    Skipped {
        /// Reason for skipping.
        reason: SkipReason,
        /// Next eligible attempt time, when known.
        next_attempt_at: Option<SystemTime>,
    },
}

/// Outcome of one category run or coalesced manual request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryRunOutcome {
    /// Category processed.
    pub category: SyncCategory,
    /// Trigger of the caller (for coalesced manual requests this is `Manual`).
    pub trigger: SyncTrigger,
    /// Result status.
    pub status: RunStatus,
    /// True when the caller joined an already running job instead of starting
    /// a duplicate request.
    pub coalesced: bool,
    /// Redacted error information for failed/rate-limited runs.
    pub error: Option<SyncErrorInfo>,
}

/// Result of one automatic cycle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CycleOutcome {
    /// Cycle start time on the scheduler clock.
    pub started_at: SystemTime,
    /// Cycle finish time on the scheduler clock.
    pub finished_at: SystemTime,
    /// Outcomes for categories that were due and attempted.
    pub outcomes: Vec<CategoryRunOutcome>,
}

/// Result of an explicit manual refresh.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManualRefreshOutcome {
    /// Outcomes for requested categories.
    pub outcomes: Vec<CategoryRunOutcome>,
    /// True when at least one category coalesced with an in-flight job.
    pub coalesced: bool,
    /// Active rate-limit resume instant, when any requested category was
    /// limited.
    pub rate_limited_until: Option<SystemTime>,
    /// Non-blocking status snapshot after the manual refresh.
    pub status: SyncStatus,
}

/// Per-category scheduler status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CategoryStatus {
    /// Category identity.
    pub category: SyncCategory,
    /// Whether a run is currently in flight.
    pub in_flight: bool,
    /// Last attempt start time.
    pub last_attempt_at: Option<SystemTime>,
    /// Last successful sync completion time.
    pub last_success_at: Option<SystemTime>,
    /// Latest unresolved category error.
    pub last_error: Option<SyncErrorInfo>,
    /// Next eligible automatic attempt time.
    pub next_attempt_at: Option<SystemTime>,
    /// Consecutive failures (reset on success).
    pub consecutive_failures: u32,
    /// Last `X-Poll-Interval` from the server.
    pub last_poll_interval: Option<Duration>,
    /// Items committed in the last modified sync.
    pub last_items: usize,
}

/// Non-blocking scheduler status snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncStatus {
    /// Whether the background loop is running.
    pub running: bool,
    /// Whether shutdown has been requested.
    pub shutting_down: bool,
    /// Configured interval.
    pub interval: SyncInterval,
    /// Convenience flag for manual mode.
    pub manual_mode: bool,
    /// Account scope.
    pub account_id: i64,
    /// Account-wide rate-limit pause, when active.
    pub paused_until: Option<SystemTime>,
    /// Categories currently in flight.
    pub in_flight: Vec<SyncCategory>,
    /// Last attempt across categories.
    pub last_attempt_at: Option<SystemTime>,
    /// Last successful sync completion across categories.
    pub last_success_at: Option<SystemTime>,
    /// Latest unresolved error across categories.
    pub last_error: Option<SyncErrorInfo>,
    /// Next scheduled automatic cycle time, when in automatic mode.
    pub next_cycle_at: Option<SystemTime>,
    /// Per-category statuses in deterministic `SyncCategory::ALL` order.
    pub categories: Vec<CategoryStatus>,
}

impl SyncStatus {
    /// Convert to an IPC-safe camelCase DTO with RFC 3339 timestamps.
    pub fn to_dto(&self) -> SyncStatusDto {
        SyncStatusDto {
            running: self.running,
            shutting_down: self.shutting_down,
            interval: self.interval,
            manual_mode: self.manual_mode,
            account_id: self.account_id,
            paused_until: format_timestamp_opt(self.paused_until),
            in_flight: self.in_flight.clone(),
            last_attempt_at: format_timestamp_opt(self.last_attempt_at),
            last_success_at: format_timestamp_opt(self.last_success_at),
            last_error: self.last_error.as_ref().map(SyncErrorDto::from),
            next_cycle_at: format_timestamp_opt(self.next_cycle_at),
            categories: self
                .categories
                .iter()
                .map(CategoryStatusDto::from)
                .collect(),
        }
    }
}

/// IPC-safe error DTO (no tokens/raw bodies).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncErrorDto {
    /// Closed error classification.
    pub kind: SyncErrorKind,
    /// Redacted message.
    pub message: String,
    /// Retryable flag.
    pub retryable: bool,
    /// `Retry-After` milliseconds.
    pub retry_after_ms: Option<u64>,
    /// RFC 3339 retry instant.
    pub retry_at: Option<String>,
    /// Rate-limit resource.
    pub resource: Option<String>,
    /// Accepted permissions header.
    pub accepted_permissions: Option<String>,
    /// Redacted endpoint label.
    pub endpoint: Option<String>,
    /// RFC 3339 observation time.
    pub occurred_at: String,
}

impl From<&SyncErrorInfo> for SyncErrorDto {
    fn from(error: &SyncErrorInfo) -> Self {
        Self {
            kind: error.kind,
            message: error.message.clone(),
            retryable: error.retryable,
            retry_after_ms: error.retry_after_ms.or_else(|| {
                error.retry_at.and_then(|at| {
                    duration_to_millis(
                        at.duration_since(error.occurred_at)
                            .unwrap_or(Duration::ZERO),
                    )
                })
            }),
            retry_at: format_timestamp_opt(error.retry_at),
            resource: error.resource.clone(),
            accepted_permissions: error.accepted_permissions.clone(),
            endpoint: error.endpoint.clone(),
            occurred_at: format_timestamp(error.occurred_at),
        }
    }
}

/// IPC-safe per-category status DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CategoryStatusDto {
    /// Category identity.
    pub category: SyncCategory,
    /// Whether a run is in flight.
    pub in_flight: bool,
    /// RFC 3339 last attempt time.
    pub last_attempt_at: Option<String>,
    /// RFC 3339 last success time.
    pub last_success_at: Option<String>,
    /// Latest unresolved error.
    pub last_error: Option<SyncErrorDto>,
    /// RFC 3339 next eligible attempt.
    pub next_attempt_at: Option<String>,
    /// Consecutive failures.
    pub consecutive_failures: u32,
    /// Last poll interval in seconds.
    pub last_poll_interval_seconds: Option<u64>,
    /// Last committed item count.
    pub last_items: usize,
}

impl From<&CategoryStatus> for CategoryStatusDto {
    fn from(status: &CategoryStatus) -> Self {
        Self {
            category: status.category,
            in_flight: status.in_flight,
            last_attempt_at: format_timestamp_opt(status.last_attempt_at),
            last_success_at: format_timestamp_opt(status.last_success_at),
            last_error: status.last_error.as_ref().map(SyncErrorDto::from),
            next_attempt_at: format_timestamp_opt(status.next_attempt_at),
            consecutive_failures: status.consecutive_failures,
            last_poll_interval_seconds: status.last_poll_interval.map(|d| d.as_secs()),
            last_items: status.last_items,
        }
    }
}

/// IPC-safe scheduler status DTO.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatusDto {
    /// Whether background sync runs.
    pub running: bool,
    /// Whether shutdown was requested.
    pub shutting_down: bool,
    /// Configured interval.
    pub interval: SyncInterval,
    /// Whether automatic cycles are disabled.
    pub manual_mode: bool,
    /// Account id.
    pub account_id: i64,
    /// RFC 3339 active account-wide pause.
    pub paused_until: Option<String>,
    /// Categories in flight.
    pub in_flight: Vec<SyncCategory>,
    /// RFC 3339 last attempt.
    pub last_attempt_at: Option<String>,
    /// RFC 3339 last success.
    pub last_success_at: Option<String>,
    /// Latest unresolved error.
    pub last_error: Option<SyncErrorDto>,
    /// RFC 3339 next cycle.
    pub next_cycle_at: Option<String>,
    /// Per-category status.
    pub categories: Vec<CategoryStatusDto>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_status(now: SystemTime) -> SyncStatus {
        let error = SyncErrorInfo {
            kind: SyncErrorKind::Server,
            message: "server error (503) for GET https://api.github.com/user: unavailable"
                .to_string(),
            retryable: true,
            retry_after_ms: None,
            retry_at: None,
            resource: None,
            accepted_permissions: None,
            endpoint: Some("GET https://api.github.com/user".to_string()),
            occurred_at: now,
        };
        SyncStatus {
            running: true,
            shutting_down: false,
            interval: SyncInterval::OneMinute,
            manual_mode: false,
            account_id: 42,
            paused_until: None,
            in_flight: vec![SyncCategory::Events],
            last_attempt_at: Some(now),
            last_success_at: Some(now),
            last_error: Some(error),
            next_cycle_at: Some(now + Duration::from_secs(60)),
            categories: vec![CategoryStatus {
                category: SyncCategory::Tasks,
                in_flight: false,
                last_attempt_at: Some(now),
                last_success_at: Some(now),
                last_error: None,
                next_attempt_at: Some(now + Duration::from_secs(60)),
                consecutive_failures: 0,
                last_poll_interval: Some(Duration::from_secs(60)),
                last_items: 3,
            }],
        }
    }

    #[test]
    fn status_dto_is_camel_case_and_contains_no_secrets() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let dto = sample_status(now).to_dto();
        let value = serde_json::to_value(&dto).unwrap();
        assert_eq!(
            value["lastSuccessAt"],
            serde_json::json!("2023-11-14T22:13:20Z")
        );
        assert_eq!(
            value["categories"][0]["lastPollIntervalSeconds"],
            serde_json::json!(60)
        );
        assert_eq!(value["lastError"]["kind"], serde_json::json!("server"));
        assert_eq!(value["lastError"]["retryable"], serde_json::json!(true));
        let serialized = value.to_string();
        assert!(!serialized.contains("test-access-token"));
        assert!(!serialized.contains("ghu_"));
        assert!(!serialized.contains("refresh_token"));
        let roundtrip: SyncStatusDto = serde_json::from_value(value).unwrap();
        assert_eq!(roundtrip, dto);
    }

    #[test]
    fn outcome_statuses_are_distinct() {
        let outcome = CategoryRunOutcome {
            category: SyncCategory::Tasks,
            trigger: SyncTrigger::Manual,
            status: RunStatus::Modified { items: 2 },
            coalesced: false,
            error: None,
        };
        assert_eq!(outcome.status, RunStatus::Modified { items: 2 });
        assert_ne!(outcome.status, RunStatus::NotModified);
    }
}

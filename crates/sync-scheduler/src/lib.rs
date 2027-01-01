//! Runtime-agnostic category sync scheduler for GitHub Desktop Widget
//! (Vikunja #16).
//!
//! # Scope
//!
//! - One centralized scheduler for background GitHub synchronization while
//!   the application runs, with configurable intervals: 1 minute by default,
//!   5/15/30/60 minutes, and a manual mode that disables automatic cycles
//!   while keeping "Refresh now" available.
//! - Category queues with single-flight per `(account_id, category)`:
//!   Tasks (Issues/PRs), Activity events, Repositories/profile, Projects v2
//!   and GraphQL contributions. Search is intentionally never polled in the
//!   background.
//! - Per-category TTLs and server restrictions: Events never polled more
//!   often than `X-Poll-Interval`; Repositories/profile every 15 minutes;
//!   Projects v2 every 5 minutes; GraphQL contributions every 30 minutes and
//!   only when enabled (Activity open) or manually.
//! - Integration with the #14 `github-api-client`: typed read-only requests,
//!   `ETag`/`If-None-Match`/304, `RateLimitTracker`, `Retry-After`/`reset`,
//!   bounded retries and `RetryPolicy` backoff with jitter.
//! - Atomic cache updates through the [`SyncCache`] port (implemented by the
//!   #15 SQLite cache adapter); failed or cancelled syncs never overwrite
//!   cached data.
//! - Non-blocking status snapshots and watch updates with the last attempt,
//!   last success and last error (redacted, IPC-safe DTO available).
//! - Cooperative shutdown cancellation for timers and in-flight requests.
//!
//! # Reuse and boundaries
//!
//! * GitHub requests and retry/rate-limit mechanics are delegated to
//!   `github-api-client`; this crate never implements its own HTTP client and
//!   never handles access/refresh tokens (those stay in #12/#13 and reach the
//!   client through `TokenProvider`).
//! * This crate has no Tauri/Svelte dependency and does not own SQLite
//!   connections. [`SyncCache`] mirrors the transactional behavior of the
//!   #15 cache (`Cache::replace_snapshot` / sync metadata) without duplicating
//!   it, and [`SyncExecutor`] lets tests substitute deterministic jobs.
//! * Runtime adapters decide when `start()`/`shutdown()` are called (app
//!   lifecycle) and how `sync://status` is forwarded to the UI.
//!
//! # Security
//!
//! Status and errors never contain tokens or raw HTTP bodies; GitHub errors
//! are already redacted by #14 and are additionally truncated. Logs are not
//! emitted by this crate. All tests use synthetic data and mock transports.

#![forbid(unsafe_code)]

mod cache;
mod category;
mod error;
mod executor;
mod github_executor;
mod interval;
mod scheduler;
mod status;

pub use cache::{CacheFailure, CacheUpdate, SyncCache, SyncCacheError};
pub use category::SyncCategory;
pub use error::{SyncErrorInfo, SyncErrorKind};
pub use executor::{
    CategorySyncResult, ExecutorRateLimitBlocks, SyncData, SyncExecutor, SyncFuture, SyncRequest,
    SyncTrigger,
};
pub use github_executor::{GitHubSyncConfig, GitHubSyncExecutor};
pub use interval::{
    SyncInterval, SyncSettings, ALLOWED_REFRESH_INTERVAL_SECONDS, DEFAULT_REFRESH_INTERVAL_SECONDS,
};
pub use scheduler::{SchedulerDependencies, SyncScheduler};
pub use status::{
    CategoryRunOutcome, CategoryStatus, CategoryStatusDto, CycleOutcome, ManualRefreshOutcome,
    RunStatus, SkipReason, SyncErrorDto, SyncStatus, SyncStatusDto,
};

/// Re-exported clock trait from #14 so runtime adapters use one clock
/// abstraction for both the API client and the scheduler.
pub use github_api_client::TimeSource;

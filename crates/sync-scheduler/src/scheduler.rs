use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use github_api_client::{
    ErrorKind, GitHubError, JitterSource, RetryPolicy, SystemJitter, TimeSource,
};
use tokio::sync::{watch, Mutex as AsyncMutex, Notify};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::cache::{CacheFailure, CacheUpdate, SyncCache};
use crate::category::{effective_interval, SyncCategory};
use crate::error::{SyncErrorInfo, SyncErrorKind};
use crate::executor::{ExecutorRateLimitBlocks, SyncExecutor, SyncRequest, SyncTrigger};
use crate::interval::{SyncInterval, SyncSettings, DEFAULT_REFRESH_INTERVAL_SECONDS};
use crate::status::{
    CategoryRunOutcome, CategoryStatus, CycleOutcome, ManualRefreshOutcome, RunStatus, SkipReason,
    SyncStatus,
};

const SHUTDOWN_TIMEOUT: Duration = Duration::from_secs(5);

/// Injectable dependencies for [`SyncScheduler`].
pub struct SchedulerDependencies {
    /// Category job executor (usually [`crate::GitHubSyncExecutor`]).
    pub executor: Arc<dyn SyncExecutor>,
    /// Atomic cache port (adapter over #15 SQLite cache).
    pub cache: Arc<dyn SyncCache>,
    /// Shared clock/sleep source (same abstraction as #14 client).
    pub time_source: Arc<dyn TimeSource>,
    /// Jitter source for failure backoff (same abstraction as #14 client).
    pub jitter: Arc<dyn JitterSource>,
    /// Retry/backoff policy reused from #14.
    pub retry_policy: RetryPolicy,
}

impl SchedulerDependencies {
    /// Build dependencies with system jitter and #14 default retry policy.
    pub fn new(
        executor: Arc<dyn SyncExecutor>,
        cache: Arc<dyn SyncCache>,
        time_source: Arc<dyn TimeSource>,
    ) -> Self {
        Self {
            executor,
            cache,
            time_source,
            jitter: Arc::new(SystemJitter::default()),
            retry_policy: RetryPolicy::default(),
        }
    }

    /// Use a custom jitter source (fixed jitter in tests).
    pub fn with_jitter(mut self, jitter: Arc<dyn JitterSource>) -> Self {
        self.jitter = jitter;
        self
    }

    /// Use a custom retry/backoff policy.
    pub fn with_retry_policy(mut self, retry_policy: RetryPolicy) -> Self {
        self.retry_policy = retry_policy;
        self
    }
}

#[derive(Default, Clone)]
struct CategoryState {
    in_flight: bool,
    last_attempt_at: Option<SystemTime>,
    last_success_at: Option<SystemTime>,
    last_error: Option<SyncErrorInfo>,
    next_attempt_at: Option<SystemTime>,
    poll_interval_until: Option<SystemTime>,
    consecutive_failures: u32,
    last_poll_interval: Option<Duration>,
    last_items: usize,
    etag: Option<String>,
    completed_seq: u64,
    last_outcome: Option<CategoryRunOutcome>,
}

struct SchedulerState {
    settings: SyncSettings,
    running: bool,
    shutting_down: bool,
    paused_until: Option<SystemTime>,
    last_attempt_at: Option<SystemTime>,
    last_success_at: Option<SystemTime>,
    categories: BTreeMap<SyncCategory, CategoryState>,
}

impl SchedulerState {
    fn new(settings: SyncSettings, now: SystemTime) -> Self {
        let initial_next = settings.interval.duration().map(|_| now);
        let categories = SyncCategory::ALL
            .iter()
            .map(|&category| {
                (
                    category,
                    CategoryState {
                        next_attempt_at: initial_next,
                        ..CategoryState::default()
                    },
                )
            })
            .collect();
        Self {
            settings,
            running: false,
            shutting_down: false,
            paused_until: None,
            last_attempt_at: None,
            last_success_at: None,
            categories,
        }
    }

    fn status_at(&self, now: SystemTime) -> SyncStatus {
        let interval = self.settings.interval;
        let paused_until = self.paused_until.filter(|until| *until > now);
        let mut categories = Vec::with_capacity(SyncCategory::ALL.len());
        let mut in_flight = Vec::new();
        let mut next_cycle_at: Option<SystemTime> = None;
        if !interval.is_manual() {
            if let Some(paused) = paused_until {
                next_cycle_at = Some(paused);
            }
        }
        for category in SyncCategory::ALL {
            let Some(cat) = self.categories.get(&category) else {
                continue;
            };
            if cat.in_flight {
                in_flight.push(category);
            } else if !interval.is_manual()
                && category.background_enabled(&self.settings)
                && !cat.in_flight
            {
                if let Some(next) = cat.next_attempt_at {
                    next_cycle_at = Some(next_cycle_at.map_or(next, |current| current.min(next)));
                }
            }
            categories.push(CategoryStatus {
                category,
                in_flight: cat.in_flight,
                last_attempt_at: cat.last_attempt_at,
                last_success_at: cat.last_success_at,
                last_error: active_error(cat.last_error.as_ref(), now).cloned(),
                next_attempt_at: cat.next_attempt_at,
                consecutive_failures: cat.consecutive_failures,
                last_poll_interval: cat.last_poll_interval,
                last_items: cat.last_items,
            });
        }
        SyncStatus {
            running: self.running,
            shutting_down: self.shutting_down,
            interval,
            manual_mode: interval.is_manual(),
            account_id: self.settings.account_id,
            paused_until,
            in_flight,
            last_attempt_at: self.last_attempt_at,
            last_success_at: self.last_success_at,
            last_error: latest_error(&self.categories, now),
            next_cycle_at,
            categories,
        }
    }
}

struct SchedulerInner {
    state: Mutex<SchedulerState>,
    executor: Arc<dyn SyncExecutor>,
    cache: Arc<dyn SyncCache>,
    time: Arc<dyn TimeSource>,
    jitter: Arc<dyn JitterSource>,
    retry_policy: RetryPolicy,
    cancel: CancellationToken,
    wake: Notify,
    status_tx: watch::Sender<SyncStatus>,
    cycle_lock: AsyncMutex<()>,
    category_locks: BTreeMap<SyncCategory, Arc<AsyncMutex<()>>>,
    background: Mutex<Option<JoinHandle<()>>>,
}

struct InFlightGuard {
    inner: Arc<SchedulerInner>,
    category: SyncCategory,
    armed: bool,
}

impl InFlightGuard {
    fn new(inner: Arc<SchedulerInner>, category: SyncCategory) -> Self {
        Self {
            inner,
            category,
            armed: true,
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let now = self.inner.time.now();
        let status = {
            let mut state = lock_mutex(&self.inner.state);
            let interval = state.settings.interval;
            if let Some(cat) = state.categories.get_mut(&self.category) {
                cat.in_flight = false;
                cat.next_attempt_at = interval.duration().map(|_| now);
            }
            state.status_at(now)
        };
        self.inner.status_tx.send_replace(status);
    }
}

/// Centralized, runtime-agnostic category sync scheduler.
///
/// Cheap methods such as [`Self::status`] never await and never touch the
/// network/cache; they only snapshot in-memory state for non-blocking UI
/// reporting. Awaiting methods perform category jobs with single-flight
/// guarantees and atomic cache commits.
pub struct SyncScheduler {
    inner: Arc<SchedulerInner>,
}

impl SyncScheduler {
    /// Create a scheduler in the stopped state.
    ///
    /// Categories are immediately eligible for the first automatic cycle when
    /// the interval is not manual; in manual mode only explicit
    /// [`Self::request_manual`] runs execute.
    pub fn new(settings: SyncSettings, dependencies: SchedulerDependencies) -> Self {
        let now = dependencies.time_source.now();
        let state = SchedulerState::new(settings, now);
        let initial_status = state.status_at(now);
        let (status_tx, _initial_rx) = watch::channel(initial_status);
        let category_locks = SyncCategory::ALL
            .iter()
            .map(|&category| (category, Arc::new(AsyncMutex::new(()))))
            .collect();
        let inner = Arc::new(SchedulerInner {
            state: Mutex::new(state),
            executor: dependencies.executor,
            cache: dependencies.cache,
            time: dependencies.time_source,
            jitter: dependencies.jitter,
            retry_policy: dependencies.retry_policy,
            cancel: CancellationToken::new(),
            wake: Notify::new(),
            status_tx,
            cycle_lock: AsyncMutex::new(()),
            category_locks,
            background: Mutex::new(None),
        });
        Self { inner }
    }

    /// Start the background sync loop while the application is running.
    ///
    /// Returns `false` when already running or after shutdown. Requires a
    /// Tokio runtime for the spawned loop.
    pub fn start(self: &Arc<Self>) -> bool {
        let mut background = lock_mutex(&self.inner.background);
        if background
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
        {
            return false;
        }
        if self.inner.cancel.is_cancelled() || self.is_shutting_down() {
            return false;
        }
        let status = self.with_state(|state| {
            state.running = true;
            let now = self.inner.time.now();
            state.status_at(now)
        });
        self.inner.status_tx.send_replace(status);
        let scheduler = Arc::clone(self);
        let handle = tokio::spawn(async move {
            scheduler.background_loop().await;
        });
        *background = Some(handle);
        true
    }

    /// Request cooperative shutdown: stop timers, cancel in-flight requests,
    /// wait for the background loop with a bounded timeout, and prevent new
    /// work. Idempotent.
    pub async fn shutdown(&self) {
        self.inner.cancel.cancel();
        self.inner.executor.cancel_all();
        let status = self.with_state(|state| {
            state.shutting_down = true;
            let now = self.inner.time.now();
            state.status_at(now)
        });
        self.inner.status_tx.send_replace(status);
        self.inner.wake.notify_waiters();
        let handle = lock_mutex(&self.inner.background).take();
        if let Some(mut handle) = handle {
            if tokio::time::timeout(SHUTDOWN_TIMEOUT, &mut handle)
                .await
                .is_err()
            {
                handle.abort();
            }
        }
        let status = self.with_state(|state| {
            state.running = false;
            let now = self.inner.time.now();
            state.status_at(now)
        });
        self.inner.status_tx.send_replace(status);
    }

    /// Change the refresh interval at runtime.
    ///
    /// Switching to or from manual mode recomputes per-category next-attempt
    /// times and wakes the background loop. Manual mode disables automatic
    /// cycles without affecting [`Self::request_manual`].
    pub fn set_interval(&self, interval: SyncInterval) {
        let now = self.inner.time.now();
        let status = self.with_state(|state| {
            state.settings.interval = interval;
            let base = interval.duration();
            for category in SyncCategory::ALL {
                let Some(cat) = state.categories.get_mut(&category) else {
                    continue;
                };
                if cat.in_flight {
                    continue;
                }
                cat.next_attempt_at = match base {
                    None => None,
                    Some(base) => Some(match cat.last_success_at {
                        Some(last_success) => add_duration(
                            last_success,
                            effective_interval(base, category, cat.last_poll_interval),
                        ),
                        None => now,
                    }),
                };
            }
            state.status_at(now)
        });
        self.inner.status_tx.send_replace(status);
        self.inner.wake.notify_one();
    }

    /// Execute one automatic cycle for currently due categories.
    ///
    /// In manual mode (or after shutdown) no categories are due, so this
    /// returns an empty outcome without issuing requests. Concurrent
    /// automatic cycles are serialized; per-category single-flight prevents
    /// duplicates with manual refreshes.
    pub async fn run_due_cycle(&self) -> CycleOutcome {
        let started_at = self.inner.time.now();
        let _cycle_guard = self.inner.cycle_lock.lock().await;
        let due = self.due_categories(started_at);
        let mut outcomes = Vec::with_capacity(due.len());
        for category in due {
            outcomes.push(self.run_single(category, SyncTrigger::Automatic).await);
        }
        let finished_at = self.inner.time.now();
        CycleOutcome {
            started_at,
            finished_at,
            outcomes,
        }
    }

    /// Explicit "Refresh now" request.
    ///
    /// Runs in priority order for the requested categories (all categories by
    /// default), coalesces with an already running category job, respects
    /// active rate-limit pauses/`Retry-After` without sleeping, and works in
    /// manual mode without starting automatic cycles.
    pub async fn request_manual(&self, scope: Option<&[SyncCategory]>) -> ManualRefreshOutcome {
        let categories = manual_scope(scope);
        let mut outcomes = Vec::with_capacity(categories.len());
        for category in categories {
            outcomes.push(self.run_single(category, SyncTrigger::Manual).await);
        }
        let status = self.status();
        let coalesced = outcomes.iter().any(|outcome| outcome.coalesced);
        let rate_limited_until = outcomes
            .iter()
            .filter_map(|outcome| match outcome.status {
                RunStatus::RateLimited { retry_at } => retry_at,
                _ => None,
            })
            .max();
        ManualRefreshOutcome {
            outcomes,
            coalesced,
            rate_limited_until,
            status,
        }
    }

    /// Non-blocking status snapshot (never awaits network/cache I/O).
    pub fn status(&self) -> SyncStatus {
        let now = self.inner.time.now();
        self.with_state(|state| state.status_at(now))
    }

    /// Subscribe to status updates (ADR `status_stream` contract).
    pub fn status_receiver(&self) -> watch::Receiver<SyncStatus> {
        self.inner.status_tx.subscribe()
    }

    /// Alias for [`Self::status_receiver`] matching ADR-001 naming.
    pub fn status_stream(&self) -> watch::Receiver<SyncStatus> {
        self.status_receiver()
    }

    /// Current configured settings.
    pub fn settings(&self) -> SyncSettings {
        self.with_state(|state| state.settings)
    }

    /// Current interval.
    pub fn interval(&self) -> SyncInterval {
        self.settings().interval
    }

    /// Whether the background loop is currently marked running.
    pub fn is_running(&self) -> bool {
        self.with_state(|state| state.running)
    }

    /// Whether shutdown has been requested.
    pub fn is_shutting_down(&self) -> bool {
        self.inner.cancel.is_cancelled() || self.with_state(|state| state.shutting_down)
    }

    async fn background_loop(self: Arc<Self>) {
        loop {
            if self.inner.cancel.is_cancelled() {
                break;
            }
            let interval = self.interval();
            if interval.is_manual() {
                tokio::select! {
                    biased;
                    _ = self.inner.cancel.cancelled() => break,
                    _ = self.inner.wake.notified() => continue,
                }
            }
            let now = self.inner.time.now();
            if !self.due_categories(now).is_empty() {
                let _ = self.run_due_cycle().await;
                if self.inner.cancel.is_cancelled() {
                    break;
                }
                continue;
            }
            let next = self.next_wakeup_at(now);
            let delay = next
                .map(|target| target.duration_since(now).unwrap_or(Duration::ZERO))
                .unwrap_or_else(|| {
                    interval
                        .duration()
                        .unwrap_or(Duration::from_secs(DEFAULT_REFRESH_INTERVAL_SECONDS))
                });
            let sleep = self.inner.time.sleep(delay);
            tokio::pin!(sleep);
            tokio::select! {
                biased;
                _ = self.inner.cancel.cancelled() => break,
                _ = self.inner.wake.notified() => continue,
                _ = &mut sleep => continue,
            }
        }
        let status = self.with_state(|state| {
            state.running = false;
            let now = self.inner.time.now();
            state.status_at(now)
        });
        self.inner.status_tx.send_replace(status);
    }

    fn due_categories(&self, now: SystemTime) -> Vec<SyncCategory> {
        if self.inner.cancel.is_cancelled() {
            return Vec::new();
        }
        let state = lock_mutex(&self.inner.state);
        if state.settings.interval.is_manual()
            || state.shutting_down
            || state.paused_until.is_some_and(|until| until > now)
        {
            return Vec::new();
        }
        SyncCategory::ALL
            .iter()
            .copied()
            .filter(|category| {
                category.background_enabled(&state.settings)
                    && state.categories.get(category).is_some_and(|cat| {
                        !cat.in_flight
                            && cat
                                .next_attempt_at
                                .is_some_and(|next_attempt| next_attempt <= now)
                    })
            })
            .collect()
    }

    fn next_wakeup_at(&self, now: SystemTime) -> Option<SystemTime> {
        let state = lock_mutex(&self.inner.state);
        if state.settings.interval.is_manual() {
            return None;
        }
        let mut next = state.paused_until.filter(|until| *until > now);
        for category in SyncCategory::ALL {
            if !category.background_enabled(&state.settings) {
                continue;
            }
            let Some(cat) = state.categories.get(&category) else {
                continue;
            };
            if cat.in_flight {
                continue;
            }
            if let Some(attempt) = cat.next_attempt_at {
                if attempt > now {
                    next = Some(next.map_or(attempt, |current| current.min(attempt)));
                }
            }
        }
        next
    }

    async fn run_single(&self, category: SyncCategory, trigger: SyncTrigger) -> CategoryRunOutcome {
        let lock = self
            .inner
            .category_locks
            .get(&category)
            .expect("category lock exists")
            .clone();
        match trigger {
            SyncTrigger::Automatic => match lock.try_lock_owned() {
                Ok(guard) => self.run_locked(category, trigger, guard).await,
                Err(_) => CategoryRunOutcome {
                    category,
                    trigger,
                    status: RunStatus::Skipped {
                        reason: SkipReason::InFlight,
                        next_attempt_at: None,
                    },
                    coalesced: false,
                    error: None,
                },
            },
            SyncTrigger::Manual => {
                let seq_before = self.with_state(|state| {
                    state
                        .categories
                        .get(&category)
                        .map_or(0, |cat| cat.completed_seq)
                });
                let guard = lock.lock_owned().await;
                let (seq_after, last_outcome) = self.with_state(|state| {
                    state.categories.get(&category).map_or((0, None), |cat| {
                        (cat.completed_seq, cat.last_outcome.clone())
                    })
                });
                if seq_after != seq_before {
                    if let Some(mut outcome) = last_outcome {
                        outcome.trigger = trigger;
                        outcome.coalesced = true;
                        return outcome;
                    }
                }
                self.run_locked(category, trigger, guard).await
            }
        }
    }

    async fn run_locked(
        &self,
        category: SyncCategory,
        trigger: SyncTrigger,
        _lock_guard: tokio::sync::OwnedMutexGuard<()>,
    ) -> CategoryRunOutcome {
        if self.inner.cancel.is_cancelled() || self.is_shutting_down() {
            let outcome = CategoryRunOutcome {
                category,
                trigger,
                status: RunStatus::Cancelled,
                coalesced: false,
                error: None,
            };
            return self.finish_run(category, None, outcome);
        }

        let now = self.inner.time.now();
        let account_id = self.with_state(|state| state.settings.account_id);
        let (state_pause, poll_floor) = self.with_state(|state| {
            (
                state.paused_until,
                state
                    .categories
                    .get(&category)
                    .and_then(|cat| cat.poll_interval_until),
            )
        });
        let blocks = self.inner.executor.rate_limit_blocks(category, now);
        let global_until = max_time(state_pause, blocks.global_until).filter(|until| *until > now);
        let category_until = blocks.category_until.filter(|until| *until > now);
        let rate_until = max_time(global_until, category_until);
        if let Some(until) = rate_until {
            let error = SyncErrorInfo::rate_limited_until(until, now);
            self.with_state(|state| {
                if let Some(global) = global_until {
                    state.paused_until = max_time(state.paused_until, Some(global));
                }
                if let Some(cat) = state.categories.get_mut(&category) {
                    cat.last_error = Some(error.clone());
                    cat.next_attempt_at = max_time(cat.next_attempt_at, Some(until));
                }
            });
            let outcome = CategoryRunOutcome {
                category,
                trigger,
                status: RunStatus::RateLimited {
                    retry_at: Some(until),
                },
                coalesced: false,
                error: Some(error),
            };
            return self.finish_run(category, None, outcome);
        }
        if let Some(until) = poll_floor.filter(|until| *until > now) {
            self.with_state(|state| {
                if let Some(cat) = state.categories.get_mut(&category) {
                    cat.next_attempt_at = max_time(cat.next_attempt_at, Some(until));
                }
            });
            let outcome = CategoryRunOutcome {
                category,
                trigger,
                status: RunStatus::Skipped {
                    reason: SkipReason::PollInterval,
                    next_attempt_at: Some(until),
                },
                coalesced: false,
                error: None,
            };
            return self.finish_run(category, None, outcome);
        }

        let attempt_time = self.inner.time.now();
        let status = self.with_state(|state| {
            state.last_attempt_at = Some(attempt_time);
            if let Some(cat) = state.categories.get_mut(&category) {
                cat.in_flight = true;
                cat.last_attempt_at = Some(attempt_time);
            }
            state.status_at(attempt_time)
        });
        self.inner.status_tx.send_replace(status);
        let mut guard = InFlightGuard::new(Arc::clone(&self.inner), category);

        let request = SyncRequest {
            account_id,
            category,
            trigger,
            now: attempt_time,
            cancel: &self.inner.cancel,
        };
        let fetch_future = self.inner.executor.fetch(request);
        tokio::pin!(fetch_future);
        let result = tokio::select! {
            biased;
            _ = self.inner.cancel.cancelled() => Err(GitHubError::Cancelled),
            result = &mut fetch_future => result,
        };
        let finished_at = self.inner.time.now();

        match result {
            Ok(result) => {
                if result.changed && result.data.is_none() {
                    self.inner.executor.on_cache_commit(category, false);
                    let error_info = SyncErrorInfo::internal(
                        "executor reported modified result without data",
                        finished_at,
                    );
                    let failure = CacheFailure {
                        account_id,
                        category,
                        failed_at: finished_at,
                        error: error_info.clone(),
                    };
                    let _ = self.inner.cache.record_failure(&failure);
                    self.with_state(|state| {
                        let base = state.settings.interval.duration();
                        if let Some(cat) = state.categories.get_mut(&category) {
                            cat.consecutive_failures = cat.consecutive_failures.saturating_add(1);
                            cat.last_error = Some(error_info.clone());
                            cat.next_attempt_at = base.map(|base| {
                                add_duration(
                                    finished_at,
                                    effective_interval(base, category, cat.last_poll_interval),
                                )
                            });
                        }
                    });
                    let outcome = CategoryRunOutcome {
                        category,
                        trigger,
                        status: RunStatus::Failed,
                        coalesced: false,
                        error: Some(error_info),
                    };
                    return self.finish_run(category, Some(&mut guard), outcome);
                }

                let changed = result.changed;
                let items = result.items;
                let update = CacheUpdate {
                    account_id,
                    category,
                    synced_at: finished_at,
                    data: if changed { result.data } else { None },
                    items: if changed { items } else { 0 },
                    etag: result.etag.clone(),
                    poll_interval: result.poll_interval,
                };
                match self.inner.cache.commit(&update) {
                    Err(cache_error) => {
                        self.inner.executor.on_cache_commit(category, false);
                        let error_info = SyncErrorInfo::cache(cache_error.to_string(), finished_at);
                        let failure = CacheFailure {
                            account_id,
                            category,
                            failed_at: finished_at,
                            error: error_info.clone(),
                        };
                        let _ = self.inner.cache.record_failure(&failure);
                        self.with_state(|state| {
                            let base = state.settings.interval.duration();
                            if let Some(cat) = state.categories.get_mut(&category) {
                                cat.consecutive_failures =
                                    cat.consecutive_failures.saturating_add(1);
                                cat.last_error = Some(error_info.clone());
                                cat.next_attempt_at = base.map(|base| {
                                    add_duration(
                                        finished_at,
                                        effective_interval(base, category, cat.last_poll_interval),
                                    )
                                });
                            }
                        });
                        let outcome = CategoryRunOutcome {
                            category,
                            trigger,
                            status: RunStatus::Failed,
                            coalesced: false,
                            error: Some(error_info),
                        };
                        self.finish_run(category, Some(&mut guard), outcome)
                    }
                    Ok(()) => {
                        self.inner.executor.on_cache_commit(category, true);
                        let blocks = self.inner.executor.rate_limit_blocks(category, finished_at);
                        let global_block = blocks.global_until.filter(|until| *until > finished_at);
                        let category_block =
                            blocks.category_until.filter(|until| *until > finished_at);
                        self.with_state(|state| {
                            let base = state.settings.interval.duration();
                            if let Some(cat) = state.categories.get_mut(&category) {
                                cat.last_success_at = Some(finished_at);
                                cat.last_error = None;
                                cat.consecutive_failures = 0;
                                if changed {
                                    cat.last_items = items;
                                }
                                cat.last_poll_interval =
                                    update.poll_interval.or(cat.last_poll_interval);
                                cat.poll_interval_until = cat
                                    .last_poll_interval
                                    .map(|poll| add_duration(finished_at, poll));
                                cat.etag = update.etag.clone();
                                let next = base.map(|base| {
                                    add_duration(
                                        finished_at,
                                        effective_interval(
                                            base,
                                            category,
                                            update.poll_interval.or(cat.last_poll_interval),
                                        ),
                                    )
                                });
                                cat.next_attempt_at = max_time(next, category_block);
                            }
                            if let Some(global) = global_block {
                                state.paused_until = max_time(state.paused_until, Some(global));
                            }
                            state.last_success_at =
                                max_time(state.last_success_at, Some(finished_at));
                        });
                        let status_value = if changed {
                            RunStatus::Modified { items }
                        } else {
                            RunStatus::NotModified
                        };
                        let outcome = CategoryRunOutcome {
                            category,
                            trigger,
                            status: status_value,
                            coalesced: false,
                            error: None,
                        };
                        self.finish_run(category, Some(&mut guard), outcome)
                    }
                }
            }
            Err(error) => {
                if error.kind() == ErrorKind::Cancelled || self.inner.cancel.is_cancelled() {
                    let outcome = CategoryRunOutcome {
                        category,
                        trigger,
                        status: RunStatus::Cancelled,
                        coalesced: false,
                        error: None,
                    };
                    return self.finish_run(category, Some(&mut guard), outcome);
                }
                let error_info = SyncErrorInfo::from_github(&error, finished_at);
                let failure = CacheFailure {
                    account_id,
                    category,
                    failed_at: finished_at,
                    error: error_info.clone(),
                };
                let _ = self.inner.cache.record_failure(&failure);
                let blocks = self.inner.executor.rate_limit_blocks(category, finished_at);
                let outcome_status = self.with_state(|state| {
                    let interval = state.settings.interval;
                    let poll_interval = state
                        .categories
                        .get(&category)
                        .and_then(|cat| cat.last_poll_interval);
                    let failures = state
                        .categories
                        .get(&category)
                        .map_or(1, |cat| cat.consecutive_failures.saturating_add(1));
                    let (next_attempt_at, global_pause, status_value) = failure_schedule(
                        FailureInput {
                            interval,
                            category,
                            failures,
                            now: finished_at,
                            error: &error,
                            poll_interval,
                            blocks,
                        },
                        &self.inner.retry_policy,
                        self.inner.jitter.as_ref(),
                    );
                    if let Some(cat) = state.categories.get_mut(&category) {
                        cat.consecutive_failures = failures;
                        cat.last_error = Some(error_info.clone());
                        cat.next_attempt_at = next_attempt_at;
                    }
                    if let Some(pause) = global_pause {
                        state.paused_until = max_time(state.paused_until, Some(pause));
                    }
                    status_value
                });
                let outcome = CategoryRunOutcome {
                    category,
                    trigger,
                    status: outcome_status,
                    coalesced: false,
                    error: Some(error_info),
                };
                self.finish_run(category, Some(&mut guard), outcome)
            }
        }
    }

    fn finish_run(
        &self,
        category: SyncCategory,
        guard: Option<&mut InFlightGuard>,
        outcome: CategoryRunOutcome,
    ) -> CategoryRunOutcome {
        let now = self.inner.time.now();
        let status = self.with_state(|state| {
            if let Some(cat) = state.categories.get_mut(&category) {
                cat.in_flight = false;
                cat.completed_seq = cat.completed_seq.saturating_add(1);
                cat.last_outcome = Some(outcome.clone());
            }
            state.status_at(now)
        });
        if let Some(guard) = guard {
            guard.disarm();
        }
        self.inner.status_tx.send_replace(status);
        outcome
    }

    fn with_state<R>(&self, f: impl FnOnce(&mut SchedulerState) -> R) -> R {
        let mut guard = lock_mutex(&self.inner.state);
        f(&mut guard)
    }
}

struct FailureInput<'a> {
    interval: SyncInterval,
    category: SyncCategory,
    failures: u32,
    now: SystemTime,
    error: &'a GitHubError,
    poll_interval: Option<Duration>,
    blocks: ExecutorRateLimitBlocks,
}

fn failure_schedule(
    input: FailureInput<'_>,
    policy: &RetryPolicy,
    jitter: &dyn JitterSource,
) -> (Option<SystemTime>, Option<SystemTime>, RunStatus) {
    let base_effective = input
        .interval
        .duration()
        .map(|base| effective_interval(base, input.category, input.poll_interval));
    let block_global = input.blocks.global_until.filter(|until| *until > input.now);
    let block_category = input
        .blocks
        .category_until
        .filter(|until| *until > input.now);
    let backoff = policy.exponential_delay(input.failures.saturating_sub(1), jitter);

    if let GitHubError::RateLimited {
        retry_after,
        retry_at,
        resource,
        ..
    } = input.error
    {
        let until = retry_at
            .or_else(|| retry_after.map(|duration| add_duration(input.now, duration)))
            .or_else(|| max_time(block_global, block_category))
            .unwrap_or_else(|| add_duration(input.now, policy.secondary_rate_limit_min_wait));
        let until = max_time(Some(until), max_time(block_global, block_category))
            .unwrap_or_else(|| add_duration(input.now, policy.secondary_rate_limit_min_wait));
        let global_pause = if retry_after.is_some() || resource.is_none() || block_global.is_some()
        {
            Some(until)
        } else {
            None
        };
        let next_attempt_at = match base_effective {
            Some(effective) => max_time(Some(add_duration(input.now, effective)), Some(until)),
            None => Some(until),
        };
        return (
            next_attempt_at,
            global_pause,
            RunStatus::RateLimited {
                retry_at: Some(until),
            },
        );
    }

    let next_attempt_at = match base_effective {
        Some(effective) if input.error.is_retryable() => {
            Some(add_duration(add_duration(input.now, effective), backoff))
        }
        Some(effective) => Some(add_duration(input.now, effective)),
        None => None,
    };
    let next_attempt_at = max_time(next_attempt_at, max_time(block_global, block_category));
    (next_attempt_at, block_global, RunStatus::Failed)
}

fn manual_scope(scope: Option<&[SyncCategory]>) -> Vec<SyncCategory> {
    match scope {
        Some(scope) => {
            let mut categories: Vec<SyncCategory> = scope
                .iter()
                .copied()
                .filter(|category| SyncCategory::ALL.contains(category))
                .collect();
            categories.sort();
            categories.dedup();
            categories
        }
        None => SyncCategory::ALL.to_vec(),
    }
}

fn active_error(error: Option<&SyncErrorInfo>, now: SystemTime) -> Option<&SyncErrorInfo> {
    error.filter(|error| {
        !(error.kind == SyncErrorKind::RateLimited
            && error.retry_at.is_some_and(|retry_at| retry_at <= now))
    })
}

fn latest_error(
    categories: &BTreeMap<SyncCategory, CategoryState>,
    now: SystemTime,
) -> Option<SyncErrorInfo> {
    categories
        .values()
        .filter_map(|category| active_error(category.last_error.as_ref(), now))
        .max_by_key(|error| error.occurred_at)
        .cloned()
}

fn lock_mutex<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn add_duration(now: SystemTime, duration: Duration) -> SystemTime {
    now.checked_add(duration)
        .unwrap_or_else(|| now + Duration::from_secs(86_400))
}

fn max_time(left: Option<SystemTime>, right: Option<SystemTime>) -> Option<SystemTime> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(value), None) | (None, Some(value)) => Some(value),
        (None, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manual_scope_is_deduplicated_and_deterministic() {
        let scope = manual_scope(Some(&[
            SyncCategory::Events,
            SyncCategory::Tasks,
            SyncCategory::Events,
        ]));
        assert_eq!(scope, vec![SyncCategory::Tasks, SyncCategory::Events]);
        assert_eq!(manual_scope(None), SyncCategory::ALL.to_vec());
    }

    #[test]
    fn state_status_reports_manual_mode_and_next_cycle() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let state = SchedulerState::new(SyncSettings::new(42), now);
        let status = state.status_at(now);
        assert!(!status.manual_mode);
        assert_eq!(status.next_cycle_at, Some(now));
        assert!(status.in_flight.is_empty());
        assert_eq!(status.categories.len(), SyncCategory::ALL.len());

        let manual = SchedulerState::new(
            SyncSettings::new(42).with_interval(SyncInterval::Manual),
            now,
        );
        let status = manual.status_at(now);
        assert!(status.manual_mode);
        assert_eq!(status.next_cycle_at, None);
    }
}

#![allow(dead_code)]

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime};

use github_api_client::{
    ContributionsData, GitHubError, Issue, ProjectV2, Repository, SleepFuture, TimeSource,
};
use sync_scheduler::{
    CacheFailure, CacheUpdate, CategorySyncResult, ExecutorRateLimitBlocks, SyncCache,
    SyncCacheError, SyncCategory, SyncData, SyncErrorInfo, SyncExecutor, SyncFuture, SyncRequest,
    SyncTrigger,
};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Deterministic clock whose `sleep` resolves only when `advance()` moves the
/// fake wall clock to the deadline.
#[derive(Clone)]
pub struct ManualClock {
    tx: watch::Sender<SystemTime>,
}

impl ManualClock {
    pub fn new(start: SystemTime) -> Self {
        let (tx, _rx) = watch::channel(start);
        Self { tx }
    }

    pub fn epoch(seconds: u64) -> Self {
        Self::new(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
    }

    pub fn current(&self) -> SystemTime {
        *self.tx.borrow()
    }

    pub fn advance(&self, duration: Duration) {
        let next = self
            .current()
            .checked_add(duration)
            .unwrap_or_else(|| self.current() + Duration::from_secs(86_400));
        self.tx.send_replace(next);
    }
}

impl TimeSource for ManualClock {
    fn now(&self) -> SystemTime {
        self.current()
    }

    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        let mut rx = self.tx.subscribe();
        let now = self.current();
        let deadline = now
            .checked_add(duration)
            .unwrap_or_else(|| now + Duration::from_secs(86_400));
        Box::pin(async move {
            while *rx.borrow_and_update() < deadline {
                if rx.changed().await.is_err() {
                    break;
                }
            }
        })
    }
}

/// Test double for the #15 SQLite cache adapter. `commit` atomically replaces
/// one category payload; a simulated transaction failure leaves previous data
/// untouched.
#[derive(Default)]
pub struct RecordingCache {
    state: Mutex<RecordingCacheState>,
}

#[derive(Default)]
struct RecordingCacheState {
    data: BTreeMap<SyncCategory, SyncData>,
    commits: Vec<CacheUpdate>,
    failures: Vec<CacheFailure>,
    fail_next_commit: bool,
    fail_next_failure_record: bool,
}

impl RecordingCache {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    pub fn fail_next_commit(&self) {
        lock(&self.state).fail_next_commit = true;
    }

    pub fn fail_next_failure_record(&self) {
        lock(&self.state).fail_next_failure_record = true;
    }

    pub fn commits(&self) -> Vec<CacheUpdate> {
        lock(&self.state).commits.clone()
    }

    pub fn commit_count(&self) -> usize {
        lock(&self.state).commits.len()
    }

    pub fn failures(&self) -> Vec<CacheFailure> {
        lock(&self.state).failures.clone()
    }

    pub fn failure_count(&self) -> usize {
        lock(&self.state).failures.len()
    }

    pub fn cached(&self, category: SyncCategory) -> Option<SyncData> {
        lock(&self.state).data.get(&category).cloned()
    }
}

impl SyncCache for RecordingCache {
    fn commit(&self, update: &CacheUpdate) -> Result<(), SyncCacheError> {
        let mut state = lock(&self.state);
        if state.fail_next_commit {
            state.fail_next_commit = false;
            return Err(SyncCacheError::new("simulated cache transaction failure"));
        }
        state.commits.push(update.clone());
        if let Some(data) = &update.data {
            state.data.insert(update.category, data.clone());
        }
        Ok(())
    }

    fn record_failure(&self, failure: &CacheFailure) -> Result<(), SyncCacheError> {
        let mut state = lock(&self.state);
        if state.fail_next_failure_record {
            state.fail_next_failure_record = false;
            return Err(SyncCacheError::new("simulated metadata failure"));
        }
        state.failures.push(failure.clone());
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordedCall {
    pub category: SyncCategory,
    pub trigger: SyncTrigger,
}

pub struct Gate {
    started: AtomicUsize,
    release_tx: watch::Sender<bool>,
}

impl Gate {
    fn new() -> Arc<Self> {
        let (release_tx, _rx) = watch::channel(false);
        Arc::new(Self {
            started: AtomicUsize::new(0),
            release_tx,
        })
    }

    fn begin(&self) {
        self.started.fetch_add(1, Ordering::SeqCst);
    }

    async fn wait(&self, cancel: &CancellationToken) -> Result<(), GitHubError> {
        let mut rx = self.release_tx.subscribe();
        loop {
            if *rx.borrow_and_update() {
                return Ok(());
            }
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(GitHubError::Cancelled),
                changed = rx.changed() => {
                    if changed.is_err() {
                        return Err(GitHubError::Cancelled);
                    }
                }
            }
        }
    }

    fn release(&self) {
        self.release_tx.send_replace(true);
    }
}

#[derive(Default)]
struct FakeExecutorState {
    calls: Vec<RecordedCall>,
    queued: BTreeMap<SyncCategory, VecDeque<Result<CategorySyncResult, GitHubError>>>,
    blocks: ExecutorRateLimitBlocks,
    cancellations: usize,
    gate: Option<Arc<Gate>>,
}

/// Scriptable executor for deterministic scheduler tests.
pub struct FakeExecutor {
    state: Mutex<FakeExecutorState>,
}

impl FakeExecutor {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(FakeExecutorState::default()),
        })
    }

    pub fn queue_result(
        &self,
        category: SyncCategory,
        result: Result<CategorySyncResult, GitHubError>,
    ) {
        lock(&self.state)
            .queued
            .entry(category)
            .or_default()
            .push_back(result);
    }

    pub fn queue_error(&self, category: SyncCategory, error: GitHubError) {
        self.queue_result(category, Err(error));
    }

    pub fn queue_not_modified(&self, category: SyncCategory) {
        self.queue_result(category, Ok(CategorySyncResult::not_modified()));
    }

    pub fn calls(&self) -> Vec<RecordedCall> {
        lock(&self.state).calls.clone()
    }

    pub fn call_count(&self) -> usize {
        lock(&self.state).calls.len()
    }

    pub fn call_count_for(&self, category: SyncCategory) -> usize {
        lock(&self.state)
            .calls
            .iter()
            .filter(|call| call.category == category)
            .count()
    }

    pub fn set_blocks(&self, blocks: ExecutorRateLimitBlocks) {
        lock(&self.state).blocks = blocks;
    }

    pub fn cancellations(&self) -> usize {
        lock(&self.state).cancellations
    }

    pub fn enable_gate(&self) -> Arc<Gate> {
        let gate = Gate::new();
        lock(&self.state).gate = Some(Arc::clone(&gate));
        gate
    }

    pub fn release_gate(&self, gate: &Gate) {
        gate.release();
    }

    pub fn gate_started(&self) -> usize {
        lock(&self.state)
            .gate
            .as_ref()
            .map_or(0, |gate| gate.started.load(Ordering::SeqCst))
    }
}

impl SyncExecutor for FakeExecutor {
    fn fetch<'a>(&'a self, request: SyncRequest<'a>) -> SyncFuture<'a> {
        Box::pin(async move {
            let gate = {
                let mut state = lock(&self.state);
                state.calls.push(RecordedCall {
                    category: request.category,
                    trigger: request.trigger,
                });
                state.gate.clone()
            };
            if let Some(gate) = gate {
                gate.begin();
                gate.wait(request.cancel).await?;
            }
            let queued = {
                let mut state = lock(&self.state);
                state
                    .queued
                    .get_mut(&request.category)
                    .and_then(VecDeque::pop_front)
            };
            match queued {
                Some(result) => result,
                None => Ok(default_result(request.category)),
            }
        })
    }

    fn rate_limit_blocks(
        &self,
        _category: SyncCategory,
        now: SystemTime,
    ) -> ExecutorRateLimitBlocks {
        let blocks = lock(&self.state).blocks;
        ExecutorRateLimitBlocks {
            global_until: blocks.global_until.filter(|until| *until > now),
            category_until: blocks.category_until.filter(|until| *until > now),
        }
    }

    fn cancel_all(&self) {
        lock(&self.state).cancellations += 1;
    }
}

/// Executor whose fetch never resolves and ignores cancellation; used to prove
/// the scheduler's own shutdown select/drop unblocks the background loop.
pub struct HangingExecutor;

impl SyncExecutor for HangingExecutor {
    fn fetch<'a>(&'a self, _request: SyncRequest<'a>) -> SyncFuture<'a> {
        Box::pin(std::future::pending())
    }
}

pub fn default_result(category: SyncCategory) -> CategorySyncResult {
    let data = match category {
        SyncCategory::Tasks => SyncData::Tasks {
            issues: vec![Issue::default()],
        },
        SyncCategory::Events => SyncData::Events { events: Vec::new() },
        SyncCategory::Repositories => SyncData::Repositories {
            profile: None,
            repositories: Some(vec![Repository::default()]),
        },
        SyncCategory::Projects => SyncData::Projects {
            projects: vec![ProjectV2::default()],
        },
        SyncCategory::Contributions => SyncData::Contributions {
            data: Box::new(ContributionsData::default()),
        },
    };
    CategorySyncResult::modified(data)
}

pub fn server_error(status: u16) -> GitHubError {
    GitHubError::Server {
        endpoint: "GET https://api.github.com/events".to_string(),
        status,
        message: "service unavailable".to_string(),
        attempts: 1,
    }
}

pub fn rate_limit_error(now: SystemTime, wait: Duration, retry_after: bool) -> GitHubError {
    GitHubError::RateLimited {
        resource: Some("core".to_string()),
        retry_after: retry_after.then_some(wait),
        retry_at: Some(now + wait),
        message: "rate limit exceeded".to_string(),
        attempts: 1,
    }
}

pub fn sample_issue() -> Issue {
    Issue {
        id: 100,
        number: 1,
        title: "Synthetic issue".to_string(),
        state: "open".to_string(),
        ..Issue::default()
    }
}

pub fn sample_events_json() -> serde_json::Value {
    serde_json::json!([{
        "id": "evt-1",
        "type": "PushEvent",
        "actor": {"id": 7, "login": "octocat"},
        "repo": {"id": 10, "name": "octocat/hello"},
        "public": true,
        "created_at": "2023-11-14T22:13:20Z"
    }])
}

pub fn sample_issues_json() -> serde_json::Value {
    serde_json::json!([{
        "id": 100,
        "number": 1,
        "title": "Synthetic issue",
        "state": "open"
    }])
}

pub fn sample_user_json() -> serde_json::Value {
    serde_json::json!({"login": "octocat", "id": 42})
}

pub fn sample_repos_json() -> serde_json::Value {
    serde_json::json!([{"id": 10, "name": "hello", "full_name": "octocat/hello"}])
}

pub fn sample_projects_json() -> serde_json::Value {
    serde_json::json!([{
        "id": 300,
        "node_id": "PVT_1",
        "title": "Roadmap",
        "number": 1,
        "state": "open"
    }])
}

pub fn contributions_json() -> serde_json::Value {
    serde_json::json!({
        "data": {
            "viewer": {
                "login": "octocat",
                "contributionsCollection": {
                    "contributionCalendar": {
                        "totalContributions": 5,
                        "weeks": []
                    },
                    "contributionYears": [2023]
                }
            },
            "rateLimit": {
                "limit": 5000,
                "remaining": 4990,
                "used": 10,
                "resetAt": "2023-11-14T23:00:00Z",
                "cost": 1
            }
        }
    })
}

pub fn contributions_partial_json() -> serde_json::Value {
    serde_json::json!({
        "data": {
            "viewer": {
                "login": "octocat",
                "contributionsCollection": {
                    "contributionCalendar": {
                        "totalContributions": 2,
                        "weeks": []
                    }
                }
            }
        },
        "errors": [
            {"message": "partial contribution data", "type": "PARTIAL"}
        ]
    })
}

pub async fn wait_until<F: FnMut() -> bool>(mut condition: F, label: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while !condition() {
        if tokio::time::Instant::now() >= deadline {
            panic!("timed out waiting for {label}");
        }
        tokio::task::yield_now().await;
    }
}

pub fn error_from_entries(errors: &[CacheFailure]) -> Option<&SyncErrorInfo> {
    errors.first().map(|failure| &failure.error)
}

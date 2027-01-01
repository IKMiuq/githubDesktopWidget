mod common;

use std::sync::Arc;
use std::time::{Duration, SystemTime};

use common::*;
use github_api_client::{
    FakeTime, FixedJitter, GitHubError, JitterSource, RetryPolicy, TimeSource,
};
use sync_scheduler::{
    CacheFailure, CacheUpdate, CategoryStatus, CategorySyncResult, ExecutorRateLimitBlocks,
    SchedulerDependencies, SyncCache, SyncCategory, SyncData, SyncErrorKind, SyncInterval,
    SyncScheduler, SyncSettings, SyncStatus, SyncTrigger,
};

fn test_retry_policy() -> RetryPolicy {
    RetryPolicy {
        max_retries: 0,
        base_delay: Duration::from_secs(2),
        max_delay: Duration::from_secs(60),
        jitter: false,
        secondary_rate_limit_min_wait: Duration::from_secs(60),
        max_retry_wait: Duration::from_secs(120),
    }
}

fn deps(
    executor: Arc<FakeExecutor>,
    cache: Arc<RecordingCache>,
    time: Arc<dyn TimeSource>,
) -> SchedulerDependencies {
    let jitter: Arc<dyn JitterSource> = Arc::new(FixedJitter(0.0));
    SchedulerDependencies::new(executor, cache, time)
        .with_jitter(jitter)
        .with_retry_policy(test_retry_policy())
}

fn category_status(status: &SyncStatus, category: SyncCategory) -> &CategoryStatus {
    status
        .categories
        .iter()
        .find(|entry| entry.category == category)
        .expect("category status present")
}

fn epoch(seconds: u64) -> SystemTime {
    SystemTime::UNIX_EPOCH + Duration::from_secs(seconds)
}

#[tokio::test]
async fn default_one_minute_schedule_respects_category_ttls_and_poll_floor() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );

    let first = scheduler.run_due_cycle().await;
    assert_eq!(first.outcomes.len(), SyncCategory::ALL.len());
    assert_eq!(executor.call_count(), 5);
    for category in SyncCategory::ALL {
        assert_eq!(executor.call_count_for(category), 1);
        assert!(cache.cached(category).is_some());
    }
    let status = scheduler.status();
    assert_eq!(status.last_success_at, Some(start));
    assert_eq!(status.last_error, None);
    assert_eq!(status.next_cycle_at, Some(start + Duration::from_secs(60)));

    time.advance(Duration::from_secs(59));
    let early = scheduler.run_due_cycle().await;
    assert!(early.outcomes.is_empty());
    assert_eq!(executor.call_count(), 5);

    time.advance(Duration::from_secs(1));
    let minute = scheduler.run_due_cycle().await;
    let due: Vec<SyncCategory> = minute
        .outcomes
        .iter()
        .map(|outcome| outcome.category)
        .collect();
    assert_eq!(due, vec![SyncCategory::Tasks, SyncCategory::Events]);
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Events), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Repositories), 1);
    assert_eq!(executor.call_count_for(SyncCategory::Projects), 1);
    assert_eq!(executor.call_count_for(SyncCategory::Contributions), 1);

    // 5 minutes: Projects v2 TTL elapses; repositories (15m) and GraphQL
    // contributions (30m) are still not polled on every minute.
    time.advance(Duration::from_secs(240));
    let five_minutes = scheduler.run_due_cycle().await;
    let five_categories: Vec<SyncCategory> = five_minutes
        .outcomes
        .iter()
        .map(|outcome| outcome.category)
        .collect();
    assert_eq!(
        five_categories,
        vec![
            SyncCategory::Tasks,
            SyncCategory::Events,
            SyncCategory::Projects
        ]
    );
    assert_eq!(executor.call_count_for(SyncCategory::Repositories), 1);
    assert_eq!(executor.call_count_for(SyncCategory::Contributions), 1);

    // 15 minutes: repositories/profile TTL elapses.
    time.advance(Duration::from_secs(600));
    let fifteen_minutes = scheduler.run_due_cycle().await;
    let fifteen_categories: Vec<SyncCategory> = fifteen_minutes
        .outcomes
        .iter()
        .map(|outcome| outcome.category)
        .collect();
    assert!(fifteen_categories.contains(&SyncCategory::Repositories));
    assert!(!fifteen_categories.contains(&SyncCategory::Contributions));
    assert_eq!(executor.call_count_for(SyncCategory::Repositories), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Contributions), 1);

    // 30 minutes: GraphQL contributions TTL elapses.
    time.advance(Duration::from_secs(900));
    let thirty_minutes = scheduler.run_due_cycle().await;
    let thirty_categories: Vec<SyncCategory> = thirty_minutes
        .outcomes
        .iter()
        .map(|outcome| outcome.category)
        .collect();
    assert!(thirty_categories.contains(&SyncCategory::Contributions));
    assert_eq!(executor.call_count_for(SyncCategory::Contributions), 2);

    // Every successful category fetch produced exactly one atomic cache commit.
    assert_eq!(cache.commit_count(), executor.call_count());
}

#[tokio::test]
async fn all_allowed_intervals_and_manual_mode() {
    let start = epoch(1_700_000_000);

    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::FiveMinutes),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );
    scheduler.run_due_cycle().await;
    assert_eq!(executor.call_count(), 5);
    time.advance(Duration::from_secs(299));
    assert!(scheduler.run_due_cycle().await.outcomes.is_empty());
    time.advance(Duration::from_secs(1));
    let due = scheduler.run_due_cycle().await;
    let categories: Vec<SyncCategory> = due
        .outcomes
        .iter()
        .map(|outcome| outcome.category)
        .collect();
    assert_eq!(
        categories,
        vec![
            SyncCategory::Tasks,
            SyncCategory::Events,
            SyncCategory::Projects
        ]
    );
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Repositories), 1);
    assert_eq!(executor.call_count_for(SyncCategory::Contributions), 1);

    // Manual mode: no automatic cycles ever run, manual refresh still works.
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );
    assert!(scheduler.run_due_cycle().await.outcomes.is_empty());
    time.advance(Duration::from_secs(3600));
    assert!(scheduler.run_due_cycle().await.outcomes.is_empty());
    assert_eq!(executor.call_count(), 0);

    let manual = scheduler.request_manual(None).await;
    assert_eq!(manual.outcomes.len(), SyncCategory::ALL.len());
    assert!(manual.outcomes.iter().all(|outcome| !outcome.coalesced));
    assert_eq!(executor.call_count(), 5);
    assert_eq!(scheduler.status().last_success_at, Some(time.current()));
    time.advance(Duration::from_secs(600));
    assert!(scheduler.run_due_cycle().await.outcomes.is_empty());
    assert_eq!(executor.call_count(), 5);

    let scoped = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(scoped.outcomes.len(), 1);
    assert_eq!(scoped.outcomes[0].category, SyncCategory::Events);
    assert_eq!(scoped.outcomes[0].trigger, SyncTrigger::Manual);
    assert_eq!(executor.call_count(), 6);
}

#[tokio::test]
async fn background_loop_syncs_while_running_and_shutdown_cancels_in_flight() {
    let start = epoch(1_700_000_000);
    let time = ManualClock::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = Arc::new(SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    ));

    assert!(scheduler.start());
    assert!(!scheduler.start(), "second start must not spawn duplicates");
    wait_until(|| executor.call_count() == 5, "initial background cycle").await;
    assert!(scheduler.is_running());
    assert_eq!(scheduler.status().last_success_at, Some(start));

    time.advance(Duration::from_secs(60));
    wait_until(|| executor.call_count() == 7, "minute background cycle").await;
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Events), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Repositories), 1);

    // Gate the next cycle so shutdown has to cancel an in-flight job.
    let _gate = executor.enable_gate();
    time.advance(Duration::from_secs(60));
    wait_until(
        || scheduler.status().in_flight.contains(&SyncCategory::Tasks),
        "in-flight background job",
    )
    .await;
    let calls_before_shutdown = executor.call_count();
    tokio::time::timeout(Duration::from_secs(1), scheduler.shutdown())
        .await
        .expect("shutdown must complete with a bounded wait");
    let status = scheduler.status();
    assert!(status.shutting_down);
    assert!(!status.running);
    assert!(status.in_flight.is_empty());
    assert!(executor.cancellations() >= 1);
    assert!(!scheduler.start(), "cannot restart after shutdown");

    time.advance(Duration::from_secs(600));
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    assert_eq!(executor.call_count(), calls_before_shutdown);
}

#[tokio::test]
async fn background_manual_mode_never_auto_polls_but_manual_refresh_works() {
    let time = ManualClock::epoch(1_700_000_000);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = Arc::new(SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    ));
    assert!(scheduler.start());
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    time.advance(Duration::from_secs(3600));
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    assert_eq!(executor.call_count(), 0);
    assert!(scheduler.is_running());
    assert!(scheduler.status().manual_mode);

    let manual = scheduler
        .request_manual(Some(&[SyncCategory::Tasks, SyncCategory::Events]))
        .await;
    assert_eq!(manual.outcomes.len(), 2);
    assert_eq!(executor.call_count(), 2);
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 1);
    assert_eq!(executor.call_count_for(SyncCategory::Events), 1);

    // Switching to automatic mode wakes the loop and schedules the next cycle.
    scheduler.set_interval(SyncInterval::OneMinute);
    time.advance(Duration::from_secs(60));
    wait_until(
        || executor.call_count() > 2,
        "cycle after switching from manual to automatic",
    )
    .await;
    scheduler.shutdown().await;
}

#[tokio::test]
async fn single_flight_coalesces_concurrent_manual_refresh() {
    let time = ManualClock::epoch(1_700_000_000);
    let executor = FakeExecutor::new();
    let gate = executor.enable_gate();
    let cache = RecordingCache::new();
    let scheduler = Arc::new(SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    ));

    let first_scheduler = Arc::clone(&scheduler);
    let first = tokio::spawn(async move {
        let scope = [SyncCategory::Events];
        first_scheduler.request_manual(Some(&scope)).await
    });
    wait_until(|| executor.gate_started() >= 1, "first request gated").await;
    assert_eq!(executor.call_count(), 1);
    assert!(scheduler.status().in_flight.contains(&SyncCategory::Events));

    let second_scheduler = Arc::clone(&scheduler);
    let second = tokio::spawn(async move {
        let scope = [SyncCategory::Events];
        second_scheduler.request_manual(Some(&scope)).await
    });
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    assert_eq!(executor.call_count(), 1, "no duplicate in-flight request");

    executor.release_gate(&gate);
    let first = tokio::time::timeout(Duration::from_secs(1), first)
        .await
        .expect("first manual refresh")
        .expect("first task");
    let second = tokio::time::timeout(Duration::from_secs(1), second)
        .await
        .expect("second manual refresh")
        .expect("second task");
    assert_eq!(executor.call_count(), 1);
    assert_eq!(executor.call_count_for(SyncCategory::Events), 1);
    assert!(!first.coalesced);
    assert!(second.coalesced);
    assert_eq!(cache.commit_count(), 1);
    assert!(scheduler.status().in_flight.is_empty());
}

#[tokio::test]
async fn manual_refresh_coalesces_with_in_flight_automatic_job() {
    let time = ManualClock::epoch(1_700_000_000);
    let executor = FakeExecutor::new();
    let gate = executor.enable_gate();
    let cache = RecordingCache::new();
    let scheduler = Arc::new(SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    ));

    let cycle_scheduler = Arc::clone(&scheduler);
    let cycle = tokio::spawn(async move { cycle_scheduler.run_due_cycle().await });
    wait_until(
        || scheduler.status().in_flight.contains(&SyncCategory::Tasks),
        "automatic Tasks job gated",
    )
    .await;
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 1);

    let manual_scheduler = Arc::clone(&scheduler);
    let manual = tokio::spawn(async move {
        let scope = [SyncCategory::Tasks];
        manual_scheduler.request_manual(Some(&scope)).await
    });
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 1);

    executor.release_gate(&gate);
    let cycle = tokio::time::timeout(Duration::from_secs(1), cycle)
        .await
        .expect("automatic cycle")
        .expect("cycle task");
    let manual = tokio::time::timeout(Duration::from_secs(1), manual)
        .await
        .expect("manual refresh")
        .expect("manual task");
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 1);
    assert_eq!(manual.outcomes.len(), 1);
    assert!(manual.outcomes[0].coalesced);
    assert_eq!(manual.outcomes[0].category, SyncCategory::Tasks);
    assert!(matches!(
        manual.outcomes[0].status,
        sync_scheduler::RunStatus::Modified { .. }
    ));
    assert_eq!(cycle.outcomes.len(), SyncCategory::ALL.len());
}

#[tokio::test]
async fn cache_commits_are_atomic_and_failures_preserve_previous_data() {
    let time = FakeTime::epoch(1_700_000_000);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );

    executor.queue_result(
        SyncCategory::Tasks,
        Ok(CategorySyncResult::modified(SyncData::Tasks {
            issues: vec![sample_issue()],
        })),
    );
    let first = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert!(matches!(
        first.outcomes[0].status,
        sync_scheduler::RunStatus::Modified { items: 1 }
    ));
    assert_eq!(cache.commit_count(), 1);
    let commit = &cache.commits()[0];
    assert_eq!(commit.account_id, 42);
    assert_eq!(commit.category, SyncCategory::Tasks);
    assert_eq!(commit.resource(), "issues");
    assert_eq!(commit.items, 1);
    assert_eq!(commit.synced_at, epoch(1_700_000_000));
    assert!(cache.cached(SyncCategory::Tasks).is_some());
    assert_eq!(scheduler.status().last_error, None);

    // 304 Not Modified updates metadata only and never replaces cached data.
    time.advance(Duration::from_secs(1));
    executor.queue_not_modified(SyncCategory::Tasks);
    let not_modified = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(
        not_modified.outcomes[0].status,
        sync_scheduler::RunStatus::NotModified
    );
    assert_eq!(cache.commit_count(), 2);
    let second = &cache.commits()[1];
    assert!(second.data.is_none());
    assert_eq!(second.items, 0);
    assert!(cache.cached(SyncCategory::Tasks).is_some());
    assert_eq!(
        scheduler.status().last_success_at,
        Some(epoch(1_700_000_001))
    );

    // Simulated atomic rollback: previous cached data and last success stay.
    time.advance(Duration::from_secs(1));
    executor.queue_result(
        SyncCategory::Events,
        Ok(CategorySyncResult::modified(SyncData::Events {
            events: Vec::new(),
        })),
    );
    cache.fail_next_commit();
    let failed = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(failed.outcomes[0].status, sync_scheduler::RunStatus::Failed);
    assert_eq!(
        failed.outcomes[0].error.as_ref().unwrap().kind,
        SyncErrorKind::Cache
    );
    assert_eq!(cache.commit_count(), 2);
    assert!(cache.cached(SyncCategory::Events).is_none());
    assert!(cache.cached(SyncCategory::Tasks).is_some());
    assert_eq!(
        cache.failures().last().unwrap().category,
        SyncCategory::Events
    );
    let status = scheduler.status();
    assert_eq!(status.last_success_at, Some(epoch(1_700_000_001)));
    assert_eq!(
        status.last_error.as_ref().unwrap().kind,
        SyncErrorKind::Cache
    );

    // Recovery: next successful commit clears the error and updates success.
    time.advance(Duration::from_secs(1));
    let recovered = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(
        recovered.outcomes[0].status,
        sync_scheduler::RunStatus::Modified { items: 0 }
    );
    assert_eq!(cache.commit_count(), 3);
    assert!(cache.cached(SyncCategory::Events).is_some());
    let status = scheduler.status();
    assert_eq!(status.last_error, None);
    assert_eq!(status.last_success_at, Some(epoch(1_700_000_003)));

    // A category failure does not prevent other categories from syncing.
    executor.queue_error(SyncCategory::Tasks, server_error(503));
    let mixed = scheduler
        .request_manual(Some(&[SyncCategory::Tasks, SyncCategory::Projects]))
        .await;
    assert_eq!(mixed.outcomes.len(), 2);
    assert_eq!(mixed.outcomes[0].status, sync_scheduler::RunStatus::Failed);
    assert!(matches!(
        mixed.outcomes[1].status,
        sync_scheduler::RunStatus::Modified { items: 1 }
    ));
    let status = scheduler.status();
    assert_eq!(
        status.last_error.as_ref().unwrap().kind,
        SyncErrorKind::Server
    );
    assert_eq!(status.last_success_at, Some(epoch(1_700_000_003)));
    assert!(status.last_error.as_ref().unwrap().retryable);
}

#[tokio::test]
async fn status_is_non_blocking_and_reports_last_success_and_error() {
    let time = ManualClock::epoch(1_700_000_000);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = Arc::new(SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    ));
    let mut receiver = scheduler.status_stream();
    assert_eq!(receiver.borrow().account_id, 42);

    let first = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(first.status.last_success_at.is_some());
    assert!(receiver.has_changed().unwrap());
    receiver.borrow_and_update();

    let gate = executor.enable_gate();
    let manual_scheduler = Arc::clone(&scheduler);
    let in_flight = tokio::spawn(async move {
        let scope = [SyncCategory::Events];
        manual_scheduler.request_manual(Some(&scope)).await
    });
    wait_until(|| executor.gate_started() >= 1, "manual request gated").await;

    // Status is a synchronous in-memory snapshot: it returns while fetch blocks.
    let status_during = scheduler.status();
    assert!(status_during.in_flight.contains(&SyncCategory::Events));
    assert!(!status_during.categories.is_empty());
    assert_eq!(
        category_status(&status_during, SyncCategory::Events).last_success_at,
        Some(epoch(1_700_000_000))
    );

    executor.release_gate(&gate);
    let _ = tokio::time::timeout(Duration::from_secs(1), in_flight)
        .await
        .expect("in-flight manual refresh")
        .expect("task");
    assert!(scheduler.status().in_flight.is_empty());

    time.advance(Duration::from_secs(5));
    executor.queue_error(SyncCategory::Events, server_error(503));
    let failed = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert_eq!(failed.outcomes[0].status, sync_scheduler::RunStatus::Failed);
    let status = scheduler.status();
    let error = status.last_error.as_ref().unwrap();
    assert_eq!(error.kind, SyncErrorKind::Server);
    assert!(error.retryable);
    assert_eq!(status.last_success_at, Some(epoch(1_700_000_000)));
    assert_eq!(
        category_status(&status, SyncCategory::Events)
            .last_error
            .as_ref()
            .unwrap()
            .kind,
        SyncErrorKind::Server
    );

    let cleared = scheduler
        .request_manual(Some(&[SyncCategory::Events]))
        .await;
    assert!(matches!(
        cleared.outcomes[0].status,
        sync_scheduler::RunStatus::Modified { .. }
    ));
    let status = scheduler.status();
    assert_eq!(status.last_error, None);
    assert_eq!(status.last_success_at, Some(epoch(1_700_000_005)));
    let dto = status.to_dto();
    assert_eq!(dto.account_id, 42);
    assert!(dto.last_error.is_none());
    assert!(dto.last_success_at.is_some());
}

#[tokio::test]
async fn failure_backoff_delays_automatic_retry_and_recovers() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );
    executor.queue_error(SyncCategory::Events, server_error(503));

    let first = scheduler.run_due_cycle().await;
    assert_eq!(first.outcomes.len(), 5);
    let status = scheduler.status();
    let events = category_status(&status, SyncCategory::Events);
    assert_eq!(events.consecutive_failures, 1);
    assert_eq!(
        events.last_error.as_ref().unwrap().kind,
        SyncErrorKind::Server
    );
    assert_eq!(events.last_success_at, None);
    // base 60s + first backoff (2s, deterministic jitter disabled).
    assert_eq!(
        events.next_attempt_at,
        Some(start + Duration::from_secs(62))
    );
    assert_eq!(
        status.last_error.as_ref().unwrap().kind,
        SyncErrorKind::Server
    );
    assert_eq!(status.last_success_at, Some(start));
    assert!(cache.cached(SyncCategory::Events).is_none());
    assert_eq!(cache.failures().len(), 1);

    time.advance(Duration::from_secs(61));
    let not_due = scheduler.run_due_cycle().await;
    assert_eq!(
        not_due
            .outcomes
            .iter()
            .map(|outcome| outcome.category)
            .collect::<Vec<_>>(),
        vec![SyncCategory::Tasks]
    );
    assert_eq!(executor.call_count_for(SyncCategory::Events), 1);

    time.advance(Duration::from_secs(1));
    let recovered = scheduler.run_due_cycle().await;
    assert_eq!(recovered.outcomes.len(), 1);
    assert_eq!(recovered.outcomes[0].category, SyncCategory::Events);
    assert!(matches!(
        recovered.outcomes[0].status,
        sync_scheduler::RunStatus::Modified { .. }
    ));
    let status = scheduler.status();
    let events = category_status(&status, SyncCategory::Events);
    assert_eq!(events.consecutive_failures, 0);
    assert_eq!(events.last_error, None);
    assert_eq!(events.last_success_at, Some(epoch(1_700_000_062)));
    assert_eq!(status.last_error, None);
    assert_eq!(status.last_success_at, Some(epoch(1_700_000_062)));
    assert!(cache.cached(SyncCategory::Events).is_some());
    assert_eq!(cache.failures().len(), 1);
}

#[tokio::test]
async fn authentication_error_is_not_retried_with_backoff() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );
    executor.queue_error(
        SyncCategory::Tasks,
        GitHubError::Authentication {
            endpoint: "GET https://api.github.com/issues".to_string(),
            message: "Bad credentials".to_string(),
        },
    );
    scheduler.run_due_cycle().await;
    let status = scheduler.status();
    let tasks = category_status(&status, SyncCategory::Tasks);
    let error = tasks.last_error.as_ref().unwrap();
    assert_eq!(error.kind, SyncErrorKind::Authentication);
    assert!(!error.retryable);
    assert_eq!(tasks.next_attempt_at, Some(start + Duration::from_secs(60)));
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), 1);
}

#[tokio::test]
async fn retry_after_pause_blocks_manual_and_automatic_until_retry_at() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );
    executor.queue_error(
        SyncCategory::Events,
        rate_limit_error(start, Duration::from_secs(120), true),
    );
    scheduler.run_due_cycle().await;
    assert_eq!(executor.call_count_for(SyncCategory::Events), 1);

    let status = scheduler.status();
    let until = start + Duration::from_secs(120);
    assert_eq!(status.paused_until, Some(until));
    let error = status.last_error.as_ref().unwrap();
    assert_eq!(error.kind, SyncErrorKind::RateLimited);
    assert!(error.retryable);
    assert_eq!(error.retry_at, Some(until));
    assert_eq!(error.retry_after_ms, Some(120_000));
    let events = category_status(&status, SyncCategory::Events);
    assert_eq!(events.next_attempt_at, Some(until));
    assert_eq!(
        cache.failures().last().unwrap().category,
        SyncCategory::Events
    );

    let tasks_before = executor.call_count_for(SyncCategory::Tasks);
    time.advance(Duration::from_secs(119));
    let blocked = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(
        blocked.outcomes[0].status,
        sync_scheduler::RunStatus::RateLimited {
            retry_at: Some(until)
        }
    );
    assert_eq!(blocked.rate_limited_until, Some(until));
    assert_eq!(executor.call_count_for(SyncCategory::Tasks), tasks_before);
    assert!(scheduler.run_due_cycle().await.outcomes.is_empty());

    time.advance(Duration::from_secs(1));
    let allowed = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert!(matches!(
        allowed.outcomes[0].status,
        sync_scheduler::RunStatus::Modified { .. }
    ));
    assert_eq!(
        executor.call_count_for(SyncCategory::Tasks),
        tasks_before + 1
    );
    assert_eq!(scheduler.status().paused_until, None);

    let recovered = scheduler.run_due_cycle().await;
    let recovered_categories: Vec<SyncCategory> = recovered
        .outcomes
        .iter()
        .map(|outcome| outcome.category)
        .collect();
    // The global Retry-After pause deferred the remaining categories from the
    // initial cycle until the pause expired; they resume together with Events.
    assert_eq!(
        recovered_categories,
        vec![
            SyncCategory::Events,
            SyncCategory::Repositories,
            SyncCategory::Projects,
            SyncCategory::Contributions
        ]
    );
    assert!(recovered
        .outcomes
        .iter()
        .all(|outcome| matches!(outcome.status, sync_scheduler::RunStatus::Modified { .. })));
    let status = scheduler.status();
    assert_eq!(status.last_error, None);
    assert!(cache.cached(SyncCategory::Events).is_some());
}

#[tokio::test]
async fn executor_rate_limit_blocks_skip_requests_without_fetching() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    executor.set_blocks(ExecutorRateLimitBlocks {
        global_until: Some(start + Duration::from_secs(90)),
        category_until: None,
    });
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );
    let manual = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert!(matches!(
        manual.outcomes[0].status,
        sync_scheduler::RunStatus::RateLimited {
            retry_at: Some(until)
        } if until == start + Duration::from_secs(90)
    ));
    assert_eq!(executor.call_count(), 0);
    assert_eq!(cache.commit_count(), 0);
    assert_eq!(
        scheduler.status().paused_until,
        Some(start + Duration::from_secs(90))
    );
}

#[tokio::test]
async fn pre_fetch_rate_limit_pause_persists_accurate_error_over_none_or_stale() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = FakeExecutor::new();
    let cache = RecordingCache::new();
    let scheduler = SyncScheduler::new(
        SyncSettings::new(42).with_interval(SyncInterval::Manual),
        deps(
            Arc::clone(&executor),
            Arc::clone(&cache),
            Arc::new(time.clone()),
        ),
    );

    let until = start + Duration::from_secs(90);
    executor.set_blocks(ExecutorRateLimitBlocks {
        global_until: Some(until),
        category_until: None,
    });
    let first = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(
        first.outcomes[0].status,
        sync_scheduler::RunStatus::RateLimited {
            retry_at: Some(until)
        }
    );
    let status = scheduler.status();
    let error = status
        .last_error
        .as_ref()
        .expect("rate-limit error present");
    assert_eq!(error.kind, SyncErrorKind::RateLimited);
    assert!(error.retryable);
    assert_eq!(error.retry_at, Some(until));
    assert_eq!(error.retry_after_ms, Some(90_000));
    assert_eq!(error.occurred_at, start);
    let tasks = category_status(&status, SyncCategory::Tasks);
    assert_eq!(
        tasks.last_error.as_ref().unwrap().kind,
        SyncErrorKind::RateLimited
    );
    assert_eq!(tasks.next_attempt_at, Some(until));
    assert_eq!(executor.call_count(), 0);

    // Produce a stale non-rate-limit error, then pause before the next fetch:
    // the status must report the fresh rate-limit error instead of the stale one.
    time.advance(Duration::from_secs(90));
    executor.set_blocks(ExecutorRateLimitBlocks::default());
    executor.queue_error(SyncCategory::Tasks, server_error(503));
    let failed = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(failed.outcomes[0].status, sync_scheduler::RunStatus::Failed);
    assert_eq!(
        scheduler.status().last_error.as_ref().unwrap().kind,
        SyncErrorKind::Server
    );

    time.advance(Duration::from_secs(5));
    let now = time.current();
    let new_until = now + Duration::from_secs(45);
    executor.set_blocks(ExecutorRateLimitBlocks {
        global_until: Some(new_until),
        category_until: None,
    });
    let paused = scheduler.request_manual(Some(&[SyncCategory::Tasks])).await;
    assert_eq!(
        paused.outcomes[0].status,
        sync_scheduler::RunStatus::RateLimited {
            retry_at: Some(new_until)
        }
    );
    let status = scheduler.status();
    let error = status.last_error.as_ref().expect("fresh rate-limit error");
    assert_eq!(error.kind, SyncErrorKind::RateLimited);
    assert_eq!(error.retry_at, Some(new_until));
    assert_eq!(error.retry_after_ms, Some(45_000));
    assert_eq!(error.occurred_at, now);
    let tasks = category_status(&status, SyncCategory::Tasks);
    let category_error = tasks.last_error.as_ref().unwrap();
    assert_eq!(category_error.kind, SyncErrorKind::RateLimited);
    assert_eq!(category_error.retry_at, Some(new_until));
    assert_eq!(category_error.occurred_at, now);
    assert_eq!(executor.call_count(), 1);
}

#[tokio::test]
async fn shutdown_aborts_hanging_fetch_and_prevents_new_work() {
    let start = epoch(1_700_000_000);
    let time = FakeTime::new(start);
    let executor = Arc::new(HangingExecutor);
    let cache = RecordingCache::new();
    let scheduler = Arc::new(SyncScheduler::new(
        SyncSettings::new(42),
        SchedulerDependencies::new(
            executor,
            Arc::clone(&cache) as Arc<dyn SyncCache>,
            Arc::new(time.clone()),
        )
        .with_retry_policy(test_retry_policy()),
    ));
    assert!(scheduler.start());
    wait_until(
        || scheduler.status().in_flight.contains(&SyncCategory::Tasks),
        "hanging fetch in flight",
    )
    .await;
    tokio::time::timeout(Duration::from_secs(1), scheduler.shutdown())
        .await
        .expect("shutdown is bounded even for a hanging executor");
    let status = scheduler.status();
    assert!(status.shutting_down);
    assert!(!status.running);
    assert!(status.in_flight.is_empty());
    assert_eq!(cache.commit_count(), 0);
    assert_eq!(cache.failure_count(), 0);

    assert!(scheduler.run_due_cycle().await.outcomes.is_empty());
    let manual = scheduler.request_manual(None).await;
    assert!(manual
        .outcomes
        .iter()
        .all(|outcome| outcome.status == sync_scheduler::RunStatus::Cancelled));
    assert_eq!(cache.commit_count(), 0);
}

#[tokio::test]
async fn status_is_send_sync_and_exposes_expected_fields() {
    let _check: fn(&CacheUpdate) -> &'static str = CacheUpdate::resource;
    let _check_failure: fn(&CacheFailure) -> &'static str = CacheFailure::resource;
    let status = SyncStatus {
        running: false,
        shutting_down: false,
        interval: SyncInterval::OneMinute,
        manual_mode: false,
        account_id: 42,
        paused_until: None,
        in_flight: Vec::new(),
        last_attempt_at: None,
        last_success_at: None,
        last_error: None,
        next_cycle_at: None,
        categories: Vec::new(),
    };
    assert_eq!(status.to_dto().account_id, 42);
}

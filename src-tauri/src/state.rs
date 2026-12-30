use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::cache::Cache;

pub const DEFAULT_HEARTBEAT_INTERVAL: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct AppState {
    shutdown: Mutex<bool>,
    shutdown_signal: Condvar,
    heartbeat: AtomicU64,
    heartbeat_interval: Duration,
    worker: Mutex<Option<JoinHandle<()>>>,
    cache: Mutex<Option<Arc<Cache>>>,
    cache_error: Mutex<Option<String>>,
}

impl AppState {
    pub fn new() -> Self {
        Self::with_heartbeat_interval(DEFAULT_HEARTBEAT_INTERVAL)
    }

    pub fn with_heartbeat_interval(heartbeat_interval: Duration) -> Self {
        Self {
            shutdown: Mutex::new(false),
            shutdown_signal: Condvar::new(),
            heartbeat: AtomicU64::new(0),
            heartbeat_interval,
            worker: Mutex::new(None),
            cache: Mutex::new(None),
            cache_error: Mutex::new(None),
        }
    }

    pub fn attach_cache(&self, cache: Arc<Cache>) {
        *self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(cache);
        *self
            .cache_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    pub fn set_cache_error(&self, message: impl Into<String>) {
        *self
            .cache_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(message.into());
    }

    pub fn cache(&self) -> Result<Arc<Cache>, String> {
        if let Some(cache) = self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return Ok(cache);
        }
        let message = self
            .cache_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Err(message.unwrap_or_else(|| "local cache is not initialized".to_string()))
    }

    pub fn start_background_worker(self: &Arc<Self>) {
        let mut worker = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        if worker.as_ref().is_some_and(|handle| !handle.is_finished()) {
            return;
        }

        let state = Arc::clone(self);
        let handle = thread::Builder::new()
            .name("widget-background".to_string())
            .spawn(move || state.worker_loop())
            .expect("failed to start background worker");
        *worker = Some(handle);
    }

    fn worker_loop(&self) {
        loop {
            let guard = self
                .shutdown
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if *guard {
                break;
            }

            let (guard, _) = self
                .shutdown_signal
                .wait_timeout(guard, self.heartbeat_interval)
                .unwrap_or_else(|poisoned| poisoned.into_inner());

            if *guard {
                break;
            }

            drop(guard);
            self.heartbeat.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn shutdown(&self) {
        {
            let mut guard = self
                .shutdown
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            *guard = true;
        }
        self.shutdown_signal.notify_all();

        let worker = self
            .worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();

        if let Some(handle) = worker {
            let _ = handle.join();
        }
    }

    pub fn is_shutting_down(&self) -> bool {
        *self
            .shutdown
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn heartbeat(&self) -> u64 {
        self.heartbeat.load(Ordering::Relaxed)
    }

    pub fn background_worker_running(&self) -> bool {
        self.worker
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .is_some_and(|handle| !handle.is_finished())
    }
}

impl Default for AppState {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn wait_for_heartbeat(state: &AppState, minimum: u64) {
        let started = Instant::now();
        while state.heartbeat() < minimum {
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "background worker did not advance the heartbeat in time"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn new_state_is_ready_and_not_shutting_down() {
        let state = AppState::new();
        assert!(!state.is_shutting_down());
        assert!(!state.background_worker_running());
        assert_eq!(state.heartbeat(), 0);
    }

    #[test]
    fn background_worker_ticks_and_stops_on_shutdown() {
        let state = Arc::new(AppState::with_heartbeat_interval(Duration::from_millis(5)));
        state.start_background_worker();
        assert!(state.background_worker_running());

        wait_for_heartbeat(&state, 1);
        wait_for_heartbeat(&state, 3);

        let started = Instant::now();
        state.shutdown();
        assert!(started.elapsed() < Duration::from_secs(1));
        assert!(state.is_shutting_down());
        assert!(!state.background_worker_running());
    }

    #[test]
    fn shutdown_is_idempotent() {
        let state = Arc::new(AppState::with_heartbeat_interval(Duration::from_millis(5)));
        state.start_background_worker();
        state.shutdown();
        state.shutdown();

        assert!(state.is_shutting_down());
        assert!(!state.background_worker_running());
    }

    #[test]
    fn starting_worker_twice_keeps_a_single_worker() {
        let state = Arc::new(AppState::with_heartbeat_interval(Duration::from_millis(5)));
        state.start_background_worker();
        state.start_background_worker();

        wait_for_heartbeat(&state, 1);
        state.shutdown();
        assert!(!state.background_worker_running());
    }
}

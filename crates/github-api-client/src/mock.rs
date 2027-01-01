//! Mock transport and fake clock for deterministic unit tests.
//!
//! These helpers are available in normal builds so downstream crates (#15,
//! #16, #22, QA) can write contract tests against the same client without
//! touching the network or real credentials.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use http::{HeaderMap, HeaderName, HeaderValue, StatusCode};

use crate::retry::{SleepFuture, TimeSource};
use crate::transport::{HttpRequest, HttpResponse, Transport, TransportError, TransportFuture};

#[derive(Debug, Default)]
struct MockState {
    queued: VecDeque<Result<HttpResponse, TransportError>>,
    requests: Vec<HttpRequest>,
}

/// Queue-based mock transport. Every sent request is recorded (with a
/// redacted `Debug` implementation) and responses/errors are returned in FIFO
/// order.
#[derive(Debug, Clone, Default)]
pub struct MockTransport {
    state: Arc<Mutex<MockState>>,
}

impl MockTransport {
    /// Create an empty mock transport.
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue a raw result.
    pub fn push_result(&self, result: Result<HttpResponse, TransportError>) {
        self.state
            .lock()
            .expect("mock transport mutex poisoned")
            .queued
            .push_back(result);
    }

    /// Queue a response with status, headers and UTF-8 body.
    pub fn push_response(&self, status: u16, headers: &[(&str, &str)], body: &str) {
        let mut header_map = HeaderMap::new();
        for (name, value) in headers {
            header_map.insert(
                HeaderName::from_bytes(name.as_bytes()).expect("valid header name"),
                HeaderValue::from_str(value).expect("valid header value"),
            );
        }
        let code = StatusCode::from_u16(status).expect("valid status code");
        self.push_result(Ok(HttpResponse {
            status: code,
            headers: header_map,
            body: body.as_bytes().to_vec(),
        }));
    }

    /// Queue a JSON response from a serializable value.
    pub fn push_json<T: serde::Serialize>(&self, status: u16, headers: &[(&str, &str)], body: &T) {
        let text = serde_json::to_string(body).expect("serialize mock JSON");
        self.push_response(status, headers, &text);
    }

    /// Queue a transport error.
    pub fn push_error(&self, error: TransportError) {
        self.push_result(Err(error));
    }

    /// Number of queued responses not yet consumed.
    pub fn queued(&self) -> usize {
        self.state
            .lock()
            .expect("mock transport mutex poisoned")
            .queued
            .len()
    }

    /// Recorded requests in send order.
    pub fn requests(&self) -> Vec<HttpRequest> {
        self.state
            .lock()
            .expect("mock transport mutex poisoned")
            .requests
            .clone()
    }

    /// Number of requests sent.
    pub fn request_count(&self) -> usize {
        self.state
            .lock()
            .expect("mock transport mutex poisoned")
            .requests
            .len()
    }

    /// Drop recorded requests and queued responses.
    pub fn clear(&self) {
        let mut state = self.state.lock().expect("mock transport mutex poisoned");
        state.requests.clear();
        state.queued.clear();
    }
}

impl Transport for MockTransport {
    fn send<'a>(&'a self, request: HttpRequest) -> TransportFuture<'a> {
        Box::pin(async move {
            let mut state = self.state.lock().expect("mock transport mutex poisoned");
            state.requests.push(request);
            state.queued.pop_front().unwrap_or_else(|| {
                Err(TransportError::Other {
                    message: "mock transport queue is empty".to_string(),
                })
            })
        })
    }
}

#[derive(Debug)]
struct FakeTimeState {
    now: SystemTime,
    sleeps: Vec<Duration>,
    block_sleeps: AtomicBool,
}

/// Deterministic clock/sleeper for retry, backoff and rate-limit tests.
///
/// `sleep` advances the fake clock immediately and records the duration. Set
/// [`FakeTime::set_block_sleeps`] to `true` to make sleeps pending forever
/// (used to test cancellation during backoff).
#[derive(Debug, Clone)]
pub struct FakeTime {
    state: Arc<Mutex<FakeTimeState>>,
}

impl FakeTime {
    /// Start at the given instant.
    pub fn new(start: SystemTime) -> Self {
        Self {
            state: Arc::new(Mutex::new(FakeTimeState {
                now: start,
                sleeps: Vec::new(),
                block_sleeps: AtomicBool::new(false),
            })),
        }
    }

    /// Start at Unix epoch + `seconds`.
    pub fn epoch(seconds: u64) -> Self {
        Self::new(SystemTime::UNIX_EPOCH + Duration::from_secs(seconds))
    }

    /// Current fake time.
    pub fn current(&self) -> SystemTime {
        self.state.lock().expect("fake time mutex poisoned").now
    }

    /// Advance the fake clock.
    pub fn advance(&self, duration: Duration) {
        let mut state = self.state.lock().expect("fake time mutex poisoned");
        state.now += duration;
    }

    /// Recorded sleep durations.
    pub fn sleeps(&self) -> Vec<Duration> {
        self.state
            .lock()
            .expect("fake time mutex poisoned")
            .sleeps
            .clone()
    }

    /// Whether sleeps are pending forever (for cancellation tests).
    pub fn set_block_sleeps(&self, block: bool) {
        self.state
            .lock()
            .expect("fake time mutex poisoned")
            .block_sleeps
            .store(block, Ordering::SeqCst);
    }
}

impl TimeSource for FakeTime {
    fn now(&self) -> SystemTime {
        self.current()
    }

    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        let block = self
            .state
            .lock()
            .expect("fake time mutex poisoned")
            .block_sleeps
            .load(Ordering::SeqCst);
        if block {
            return Box::pin(std::future::pending::<()>());
        }
        {
            let mut state = self.state.lock().expect("fake time mutex poisoned");
            state.sleeps.push(duration);
            state.now += duration;
        }
        Box::pin(std::future::ready(()))
    }
}

/// Convenience alias for boxed async test blocks.
pub type BoxedFuture<T> = Pin<Box<dyn Future<Output = T> + Send>>;

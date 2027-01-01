//! Retry policy, exponential backoff with jitter, and injectable clock/sleep.

use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::pin::Pin;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

/// Boxed sleep future used by [`TimeSource`].
pub type SleepFuture<'a> = Pin<Box<dyn Future<Output = ()> + Send + 'a>>;

/// Bounded retry policy. Defaults follow the feasibility report:
/// up to 3 retries, 1s base backoff, 60s max backoff, jitter enabled, at
/// least 60s for secondary rate limits without `Retry-After`/reset, and a
/// 120s cap for in-request waiting (longer pauses are returned to the
/// scheduler as `RateLimited { retry_at }` instead of blocking a request).
#[derive(Debug, Clone)]
pub struct RetryPolicy {
    /// Number of retries after the initial attempt (0 = single attempt).
    pub max_retries: u32,
    /// Base delay for exponential backoff.
    pub base_delay: Duration,
    /// Maximum delay for exponential backoff.
    pub max_delay: Duration,
    /// Apply jitter to exponential backoff (recommended).
    pub jitter: bool,
    /// Minimum pause for a secondary rate limit when no Retry-After/reset is present.
    pub secondary_rate_limit_min_wait: Duration,
    /// Longest automatic in-request wait; longer pauses are surfaced as errors.
    pub max_retry_wait: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            max_retries: 3,
            base_delay: Duration::from_secs(1),
            max_delay: Duration::from_secs(60),
            jitter: true,
            secondary_rate_limit_min_wait: Duration::from_secs(60),
            max_retry_wait: Duration::from_secs(120),
        }
    }
}

impl RetryPolicy {
    /// Convenience constructor for tests and callers with explicit values.
    pub fn new(
        max_retries: u32,
        base_delay: Duration,
        max_delay: Duration,
        secondary_rate_limit_min_wait: Duration,
        max_retry_wait: Duration,
    ) -> Self {
        Self {
            max_retries,
            base_delay,
            max_delay,
            jitter: true,
            secondary_rate_limit_min_wait,
            max_retry_wait,
        }
    }

    /// Disable or enable jitter (enabled by default).
    pub fn with_jitter(mut self, jitter: bool) -> Self {
        self.jitter = jitter;
        self
    }

    /// Exponential delay for retry `retry_index` (0-based) with equal jitter:
    /// `[exp/2, exp]` when jitter is enabled, otherwise `exp`.
    pub fn exponential_delay(&self, retry_index: u32, jitter: &dyn JitterSource) -> Duration {
        let exponent = retry_index.min(20);
        let multiplier = 1u32 << exponent;
        let raw = self
            .base_delay
            .saturating_mul(multiplier)
            .min(self.max_delay)
            .max(Duration::from_millis(1));
        if !self.jitter {
            return raw;
        }
        let half = raw / 2;
        let unit = jitter.unit().clamp(0.0, 1.0);
        let span_nanos = (raw - half).as_nanos() as f64;
        let extra = Duration::from_nanos((span_nanos * unit) as u64);
        half.saturating_add(extra)
    }
}

/// Source of randomness for backoff jitter. Tests can provide a fixed value.
pub trait JitterSource: Send + Sync {
    /// Return a uniform value in `[0.0, 1.0]`.
    fn unit(&self) -> f64;
}

/// OS-seeded, std-only jitter source (no `rand` dependency).
#[derive(Debug, Default)]
pub struct SystemJitter {
    counter: AtomicU64,
}

impl JitterSource for SystemJitter {
    fn unit(&self) -> f64 {
        let state = RandomState::new();
        let mut hasher = state.build_hasher();
        hasher.write_u64(self.counter.fetch_add(1, Ordering::Relaxed));
        hasher.write_u64(
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0),
        );
        let value = hasher.finish() >> 11;
        value as f64 / ((1u64 << 53) as f64)
    }
}

/// Fixed jitter value for deterministic tests.
#[derive(Debug, Clone, Copy)]
pub struct FixedJitter(pub f64);

impl JitterSource for FixedJitter {
    fn unit(&self) -> f64 {
        self.0.clamp(0.0, 1.0)
    }
}

/// Injectable wall clock and sleep primitive so rate-limit/backoff behavior
/// can be tested with a fake clock.
pub trait TimeSource: Send + Sync {
    /// Current wall-clock time.
    fn now(&self) -> SystemTime;
    /// Sleep for `duration`.
    fn sleep(&self, duration: Duration) -> SleepFuture<'_>;
}

/// Production time source backed by `SystemTime` and `tokio::time::sleep`.
#[derive(Debug, Default)]
pub struct SystemTimeSource;

impl TimeSource for SystemTimeSource {
    fn now(&self) -> SystemTime {
        SystemTime::now()
    }

    fn sleep(&self, duration: Duration) -> SleepFuture<'_> {
        Box::pin(tokio::time::sleep(duration))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exponential_backoff_is_bounded_and_has_equal_jitter() {
        let policy = RetryPolicy {
            base_delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(10),
            jitter: true,
            ..RetryPolicy::default()
        };
        let low = policy.exponential_delay(0, &FixedJitter(0.0));
        let high = policy.exponential_delay(0, &FixedJitter(1.0));
        assert_eq!(low, Duration::from_secs(1));
        assert_eq!(high, Duration::from_secs(2));
        assert_eq!(
            policy.exponential_delay(10, &FixedJitter(1.0)),
            Duration::from_secs(10)
        );
    }

    #[test]
    fn no_jitter_returns_exact_exponential_value() {
        let policy = RetryPolicy {
            base_delay: Duration::from_millis(100),
            max_delay: Duration::from_secs(1),
            jitter: false,
            ..RetryPolicy::default()
        };
        assert_eq!(
            policy.exponential_delay(2, &FixedJitter(0.9)),
            Duration::from_millis(400)
        );
    }
}

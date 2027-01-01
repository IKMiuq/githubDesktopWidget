//! Central rate-limit accounting for REST and GraphQL.
//!
//! Response headers are authoritative (`x-ratelimit-*`, `Retry-After`). The
//! tracker keeps the latest snapshot per resource (`core`, `search`,
//! `graphql`, ...), plus a global pause for secondary rate limits, so callers
//! can avoid hammering GitHub across endpoints and categories.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use http::HeaderMap;
use serde::{Deserialize, Serialize};
use time::format_description::well_known::Rfc3339;
use time::OffsetDateTime;

/// Latest known rate-limit state for one resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RateLimitSnapshot {
    /// Resource name (`core`, `search`, `graphql`, ...).
    pub resource: String,
    /// `x-ratelimit-limit`.
    pub limit: Option<u64>,
    /// `x-ratelimit-remaining`.
    pub remaining: Option<u64>,
    /// `x-ratelimit-used`.
    pub used: Option<u64>,
    /// `x-ratelimit-reset` as a wall-clock instant.
    pub reset_at: Option<SystemTime>,
}

impl RateLimitSnapshot {
    /// True when the primary quota is exhausted and reset is in the future.
    pub fn is_exhausted(&self, now: SystemTime) -> bool {
        self.remaining == Some(0) && self.reset_at.map(|reset| reset > now).unwrap_or(false)
    }

    /// Duration until reset, when exhausted.
    pub fn retry_after(&self, now: SystemTime) -> Option<Duration> {
        if !self.is_exhausted(now) {
            return None;
        }
        self.reset_at
            .map(|reset| reset.duration_since(now).unwrap_or(Duration::ZERO))
    }
}

/// GraphQL `rateLimit` object (body fallback; headers remain authoritative).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphQlRateLimit {
    /// Hourly points limit.
    #[serde(default)]
    pub limit: Option<u64>,
    /// Remaining points.
    #[serde(default)]
    pub remaining: Option<u64>,
    /// Used points.
    #[serde(default)]
    pub used: Option<u64>,
    /// RFC 3339 reset instant.
    #[serde(rename = "resetAt", default)]
    pub reset_at: Option<String>,
    /// Cost of the executed query.
    #[serde(default)]
    pub cost: Option<u64>,
}

impl GraphQlRateLimit {
    /// Convert the body object into a tracker snapshot (`graphql` resource).
    pub fn to_snapshot(&self, now: SystemTime) -> RateLimitSnapshot {
        let reset_at = self.reset_at.as_deref().and_then(parse_rfc3339);
        let fallback_reset = if self.remaining == Some(0) {
            now.checked_add(Duration::from_secs(60)).unwrap_or(now)
        } else {
            now
        };
        RateLimitSnapshot {
            resource: "graphql".to_string(),
            limit: self.limit,
            remaining: self.remaining,
            used: self.used,
            reset_at: Some(reset_at.unwrap_or(fallback_reset)),
        }
    }

    /// True when the GraphQL points budget is exhausted.
    pub fn is_exhausted(&self, now: SystemTime) -> bool {
        self.remaining == Some(0)
            && self
                .reset_at
                .as_deref()
                .and_then(parse_rfc3339)
                .map(|reset| reset > now)
                .unwrap_or(true)
    }
}

#[derive(Debug, Default)]
struct TrackerState {
    resources: HashMap<String, RateLimitSnapshot>,
    global_blocked_until: Option<SystemTime>,
}

/// Shared, thread-safe rate-limit tracker.
#[derive(Debug, Default)]
pub struct RateLimitTracker {
    inner: Mutex<TrackerState>,
}

impl RateLimitTracker {
    /// Create an empty tracker.
    pub fn new() -> Self {
        Self::default()
    }

    /// Update snapshots from response headers. Returns the snapshot parsed
    /// from this response, when rate-limit headers were present.
    pub fn update_from_headers(
        &self,
        headers: &HeaderMap,
        default_resource: &str,
        _now: SystemTime,
    ) -> Option<RateLimitSnapshot> {
        let resource = headers
            .get("x-ratelimit-resource")
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(default_resource)
            .to_string();
        let limit = header_u64(headers, "x-ratelimit-limit");
        let remaining = header_u64(headers, "x-ratelimit-remaining");
        let used = header_u64(headers, "x-ratelimit-used");
        let reset_at = header_u64(headers, "x-ratelimit-reset")
            .and_then(|seconds| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds)));
        if limit.is_none() && remaining.is_none() && used.is_none() && reset_at.is_none() {
            return None;
        }
        let snapshot = RateLimitSnapshot {
            resource: resource.clone(),
            limit,
            remaining,
            used,
            reset_at,
        };
        let mut state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.resources.insert(resource, snapshot.clone());
        Some(snapshot)
    }

    /// Record a snapshot obtained from a GraphQL response body. Does not
    /// overwrite a snapshot with a later reset/header-derived state unless
    /// the body reports exhaustion.
    pub fn record_graphql_body(
        &self,
        body: &GraphQlRateLimit,
        now: SystemTime,
    ) -> RateLimitSnapshot {
        let snapshot = body.to_snapshot(now);
        let mut state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        let should_replace = match state.resources.get("graphql") {
            None => true,
            Some(existing) => {
                // Headers are authoritative; only add body data when headers
                // did not update this resource yet (same timestamp absent) or
                // the body says the budget is exhausted.
                existing.remaining == Some(0) || body.remaining == Some(0)
            }
        };
        if should_replace {
            state
                .resources
                .insert("graphql".to_string(), snapshot.clone());
        }
        snapshot
    }

    /// Insert or replace a snapshot directly.
    pub fn record_snapshot(&self, snapshot: RateLimitSnapshot) {
        let mut state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.resources.insert(snapshot.resource.clone(), snapshot);
    }

    /// Latest snapshot for a resource.
    pub fn snapshot(&self, resource: &str) -> Option<RateLimitSnapshot> {
        let state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.resources.get(resource).cloned()
    }

    /// Snapshot of every known resource.
    pub fn snapshots(&self) -> HashMap<String, RateLimitSnapshot> {
        let state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.resources.clone()
    }

    /// Pause all resources until `until` (secondary rate limit / Retry-After).
    pub fn block_global_until(&self, until: SystemTime) {
        let mut state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.global_blocked_until = Some(match state.global_blocked_until {
            Some(existing) if existing > until => existing,
            _ => until,
        });
    }

    /// Current global pause instant, if any.
    pub fn global_blocked_until(&self) -> Option<SystemTime> {
        let state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.global_blocked_until
    }

    /// When the next request for `resource` may be sent.
    pub fn blocked_until(&self, resource: &str, now: SystemTime) -> Option<SystemTime> {
        let state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        let mut until: Option<SystemTime> = None;
        if let Some(global) = state.global_blocked_until {
            if global > now {
                until = Some(global);
            }
        }
        if let Some(snapshot) = state.resources.get(resource) {
            if let Some(reset) = snapshot.reset_at {
                if snapshot.remaining == Some(0) && reset > now {
                    until = Some(match until {
                        Some(current) if current > reset => current,
                        _ => reset,
                    });
                }
            }
        }
        until
    }

    /// Duration until `resource` is unblocked, if currently blocked.
    pub fn wait_duration(&self, resource: &str, now: SystemTime) -> Option<Duration> {
        self.blocked_until(resource, now)
            .map(|until| until.duration_since(now).unwrap_or(Duration::ZERO))
    }

    /// Clear all tracked state (for example on Disconnect/tests).
    pub fn clear(&self) {
        let mut state = self
            .inner
            .lock()
            .expect("rate limit tracker mutex poisoned");
        state.resources.clear();
        state.global_blocked_until = None;
    }
}

/// Parse a numeric header value.
pub fn header_u64(headers: &HeaderMap, name: &str) -> Option<u64> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .and_then(|text| text.trim().parse::<u64>().ok())
}

/// Parse `X-Poll-Interval` (seconds) into a duration.
pub fn header_poll_interval(headers: &HeaderMap) -> Option<Duration> {
    header_u64(headers, "x-poll-interval").map(Duration::from_secs)
}

/// Parse `Retry-After` as delta-seconds or an HTTP-date.
pub fn parse_retry_after(value: &str, now: SystemTime) -> Option<Duration> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(seconds) = trimmed.parse::<u64>() {
        // Clamp absurd values (e.g. malformed/malicious headers) to one year
        // so deadline arithmetic stays safe and never panics.
        return Some(Duration::from_secs(seconds.min(31_536_000)));
    }
    let date = httpdate::parse_http_date(trimmed).ok()?;
    match date.duration_since(now) {
        Ok(duration) => Some(duration),
        Err(_) => Some(Duration::ZERO),
    }
}

/// Read and parse `Retry-After` from response headers.
pub fn header_retry_after(headers: &HeaderMap, now: SystemTime) -> Option<Duration> {
    headers
        .get("retry-after")
        .and_then(|value| value.to_str().ok())
        .and_then(|text| parse_retry_after(text, now))
}

/// Parse an RFC 3339 timestamp (`time` crate).
pub fn parse_rfc3339(value: &str) -> Option<SystemTime> {
    let parsed = OffsetDateTime::parse(value, &Rfc3339).ok()?;
    let seconds = parsed.unix_timestamp();
    if seconds < 0 {
        return None;
    }
    SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(seconds as u64))
}

#[cfg(test)]
mod tests {
    use super::*;
    use http::HeaderValue;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                HeaderValue::from_str(value).unwrap(),
            );
        }
        map
    }

    #[test]
    fn parses_retry_after_seconds_and_http_date() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        assert_eq!(parse_retry_after("30", now), Some(Duration::from_secs(30)));
        let date = httpdate::fmt_http_date(now + Duration::from_secs(45));
        assert_eq!(parse_retry_after(&date, now), Some(Duration::from_secs(45)));
        assert_eq!(parse_retry_after("not-a-date", now), None);
    }

    #[test]
    fn tracks_resources_independently() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let tracker = RateLimitTracker::new();
        tracker.update_from_headers(
            &headers(&[
                ("x-ratelimit-resource", "core"),
                ("x-ratelimit-limit", "5000"),
                ("x-ratelimit-remaining", "0"),
                ("x-ratelimit-reset", "1700003600"),
            ]),
            "core",
            now,
        );
        tracker.update_from_headers(
            &headers(&[
                ("x-ratelimit-resource", "search"),
                ("x-ratelimit-limit", "30"),
                ("x-ratelimit-remaining", "29"),
                ("x-ratelimit-reset", "1700000060"),
            ]),
            "search",
            now,
        );
        assert_eq!(
            tracker.wait_duration("core", now),
            Some(Duration::from_secs(3600))
        );
        assert_eq!(tracker.wait_duration("search", now), None);
        assert_eq!(tracker.snapshot("core").unwrap().remaining, Some(0));
        assert_eq!(tracker.snapshot("search").unwrap().remaining, Some(29));
    }

    #[test]
    fn parses_graphql_reset_at() {
        let rl = GraphQlRateLimit {
            limit: Some(5000),
            remaining: Some(0),
            used: Some(5000),
            reset_at: Some("2026-12-30T12:00:00Z".to_string()),
            cost: Some(1),
        };
        let snapshot = rl.to_snapshot(SystemTime::UNIX_EPOCH);
        assert_eq!(snapshot.resource, "graphql");
        assert_eq!(snapshot.remaining, Some(0));
        assert!(snapshot.reset_at.unwrap() > SystemTime::UNIX_EPOCH);
    }
}

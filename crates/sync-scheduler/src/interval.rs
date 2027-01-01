use std::time::Duration;

use serde::{Deserialize, Serialize};

/// Default GitHub sync interval: 1 minute (PRD FR-SYNC-2).
pub const DEFAULT_REFRESH_INTERVAL_SECONDS: u64 = 60;

/// Supported automatic intervals in seconds (PRD FR-SYNC-2 / AC-SYNC-1).
pub const ALLOWED_REFRESH_INTERVAL_SECONDS: [u64; 5] = [60, 300, 900, 1800, 3600];

/// Configured GitHub synchronization cadence.
///
/// Independent from the 24-hour application update check and the 10-minute
/// notification throttle.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncInterval {
    /// 60 seconds (default).
    #[default]
    OneMinute,
    /// 5 minutes.
    FiveMinutes,
    /// 15 minutes.
    FifteenMinutes,
    /// 30 minutes.
    ThirtyMinutes,
    /// 60 minutes.
    SixtyMinutes,
    /// Automatic cycles disabled; manual refresh still works.
    Manual,
}

impl SyncInterval {
    /// All supported values in ascending order, followed by manual mode.
    pub const ALL: [Self; 6] = [
        Self::OneMinute,
        Self::FiveMinutes,
        Self::FifteenMinutes,
        Self::ThirtyMinutes,
        Self::SixtyMinutes,
        Self::Manual,
    ];

    /// Automatic interval duration, or `None` in manual mode.
    pub fn duration(self) -> Option<Duration> {
        self.as_seconds().map(Duration::from_secs)
    }

    /// Automatic interval in seconds, or `None` in manual mode.
    pub fn as_seconds(self) -> Option<u64> {
        match self {
            Self::OneMinute => Some(60),
            Self::FiveMinutes => Some(300),
            Self::FifteenMinutes => Some(900),
            Self::ThirtyMinutes => Some(1800),
            Self::SixtyMinutes => Some(3600),
            Self::Manual => None,
        }
    }

    /// Parse a configured interval in seconds.
    ///
    /// `0` maps to [`Self::Manual`]; only `60/300/900/1800/3600` and `0` are
    /// accepted. Other values are rejected rather than silently widened.
    pub fn from_seconds(seconds: u64) -> Option<Self> {
        match seconds {
            0 => Some(Self::Manual),
            60 => Some(Self::OneMinute),
            300 => Some(Self::FiveMinutes),
            900 => Some(Self::FifteenMinutes),
            1800 => Some(Self::ThirtyMinutes),
            3600 => Some(Self::SixtyMinutes),
            _ => None,
        }
    }

    /// True when automatic background cycles are disabled.
    pub fn is_manual(self) -> bool {
        matches!(self, Self::Manual)
    }
}

/// Scheduler settings reused by the runtime adapter.
///
/// Mirrors the non-secret sync portion of settings #11; `account_id` matches
/// the SQLite cache account key from #15. Invalid/unsupported intervals are
/// rejected at construction time and default to 1 minute.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SyncSettings {
    /// Active GitHub account id (`accounts.id` in the #15 cache).
    pub account_id: i64,
    /// Automatic refresh cadence (default 60 seconds).
    pub interval: SyncInterval,
    /// GraphQL contributions are background-polled only when the Activity
    /// view is open (or on explicit manual refresh).
    pub contributions_enabled: bool,
}

impl Default for SyncSettings {
    fn default() -> Self {
        Self {
            account_id: 0,
            interval: SyncInterval::default(),
            contributions_enabled: true,
        }
    }
}

impl SyncSettings {
    /// Settings for one account with the default 1-minute interval.
    pub fn new(account_id: i64) -> Self {
        Self {
            account_id,
            ..Self::default()
        }
    }

    /// Override the sync interval.
    pub fn with_interval(mut self, interval: SyncInterval) -> Self {
        self.interval = interval;
        self
    }

    /// Enable/disable background GraphQL contributions polling.
    pub fn with_contributions_enabled(mut self, enabled: bool) -> Self {
        self.contributions_enabled = enabled;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_interval_is_one_minute() {
        assert_eq!(SyncInterval::default(), SyncInterval::OneMinute);
        let settings = SyncSettings::new(42);
        assert_eq!(settings.interval, SyncInterval::OneMinute);
        assert_eq!(settings.interval.duration(), Some(Duration::from_secs(60)));
        assert!(settings.contributions_enabled);
    }

    #[test]
    fn supported_intervals_and_manual_mode_are_exact() {
        let seconds: Vec<Option<u64>> = SyncInterval::ALL
            .iter()
            .map(|interval| interval.as_seconds())
            .collect();
        assert_eq!(
            seconds,
            vec![Some(60), Some(300), Some(900), Some(1800), Some(3600), None]
        );
        assert!(SyncInterval::Manual.is_manual());
        assert_eq!(SyncInterval::Manual.duration(), None);

        for interval in SyncInterval::ALL {
            let seconds = interval.as_seconds().unwrap_or(0);
            assert_eq!(SyncInterval::from_seconds(seconds), Some(interval));
        }
        assert_eq!(SyncInterval::from_seconds(0), Some(SyncInterval::Manual));
        assert_eq!(SyncInterval::from_seconds(120), None);
        assert_eq!(SyncInterval::from_seconds(3601), None);
        assert_eq!(ALLOWED_REFRESH_INTERVAL_SECONDS, [60, 300, 900, 1800, 3600]);
        assert_eq!(DEFAULT_REFRESH_INTERVAL_SECONDS, 60);
    }

    #[test]
    fn settings_serialize_without_secret_fields() {
        let settings = SyncSettings::new(42).with_interval(SyncInterval::Manual);
        let value = serde_json::to_value(settings).unwrap();
        assert_eq!(value["accountId"], serde_json::json!(42));
        assert_eq!(value["interval"], serde_json::json!("manual"));
        assert_eq!(value["contributionsEnabled"], serde_json::json!(true));
        let serialized = value.to_string();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("secret"));
    }
}

use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::interval::SyncSettings;

/// Background-synchronized data categories.
///
/// Search is deliberately absent: it is executed only on user input with
/// debounce/cancellation and never polled by the scheduler (PRD FR-SYNC-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncCategory {
    /// Issues, pull requests and derived notification sources.
    Tasks,
    /// GitHub Events for the Activity feed (honors `X-Poll-Interval`).
    Events,
    /// Authenticated profile and repositories.
    Repositories,
    /// Organization Projects v2.
    Projects,
    /// GraphQL contributions collection (no ETag/304, expensive points).
    Contributions,
}

impl SyncCategory {
    /// All categories in deterministic execution order.
    pub const ALL: [Self; 5] = [
        Self::Tasks,
        Self::Events,
        Self::Repositories,
        Self::Projects,
        Self::Contributions,
    ];

    /// Stable resource key used in cache/sync metadata (`sync_metadata.resource`).
    pub fn resource(self) -> &'static str {
        match self {
            Self::Tasks => "issues",
            Self::Events => "events",
            Self::Repositories => "repositories",
            Self::Projects => "projects",
            Self::Contributions => "contributions",
        }
    }

    /// Category TTL from ADR-001 §7 / PRD FR-SYNC-3.
    pub fn ttl(self) -> Duration {
        match self {
            Self::Tasks | Self::Events => Duration::ZERO,
            Self::Repositories => Duration::from_secs(15 * 60),
            Self::Projects => Duration::from_secs(5 * 60),
            Self::Contributions => Duration::from_secs(30 * 60),
        }
    }

    /// Whether the category participates in automatic background cycles.
    pub fn background_enabled(self, settings: &SyncSettings) -> bool {
        match self {
            Self::Contributions => settings.contributions_enabled,
            _ => true,
        }
    }
}

/// Effective automatic interval for a category:
/// `max(user interval, category TTL, server poll floor)`.
pub(crate) fn effective_interval(
    base: Duration,
    category: SyncCategory,
    poll_interval: Option<Duration>,
) -> Duration {
    let mut effective = base.max(category.ttl());
    if let Some(poll) = poll_interval {
        effective = effective.max(poll);
    }
    effective
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::interval::SyncInterval;

    #[test]
    fn category_policies_match_adr_and_prd() {
        let settings = SyncSettings::default();
        assert!(SyncCategory::Tasks.background_enabled(&settings));
        assert!(SyncCategory::Events.background_enabled(&settings));
        assert!(SyncCategory::Repositories.background_enabled(&settings));
        assert!(SyncCategory::Projects.background_enabled(&settings));
        assert!(SyncCategory::Contributions.background_enabled(&settings));

        let disabled = SyncSettings::default().with_contributions_enabled(false);
        assert!(!SyncCategory::Contributions.background_enabled(&disabled));

        let minute = SyncInterval::OneMinute.duration().unwrap();
        assert_eq!(
            effective_interval(minute, SyncCategory::Tasks, None),
            Duration::from_secs(60)
        );
        assert_eq!(
            effective_interval(minute, SyncCategory::Events, Some(Duration::from_secs(120))),
            Duration::from_secs(120)
        );
        assert_eq!(
            effective_interval(minute, SyncCategory::Repositories, None),
            Duration::from_secs(15 * 60)
        );
        assert_eq!(
            effective_interval(minute, SyncCategory::Projects, None),
            Duration::from_secs(5 * 60)
        );
        assert_eq!(
            effective_interval(minute, SyncCategory::Contributions, None),
            Duration::from_secs(30 * 60)
        );
        assert_eq!(
            effective_interval(
                SyncInterval::SixtyMinutes.duration().unwrap(),
                SyncCategory::Projects,
                None
            ),
            Duration::from_secs(60 * 60)
        );
    }

    #[test]
    fn resources_are_stable_and_unique() {
        let resources: Vec<&str> = SyncCategory::ALL
            .iter()
            .map(|category| category.resource())
            .collect();
        assert_eq!(
            resources,
            vec![
                "issues",
                "events",
                "repositories",
                "projects",
                "contributions"
            ]
        );
    }
}

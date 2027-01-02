use std::collections::HashSet;

use github_api_client::{
    ContributionLevel as ApiContributionLevel, ContributionsData, GitHubEvent, GraphQlOutcome,
};
use serde::{Deserialize, Serialize};

use crate::common::{json_bool, json_str, json_u64, non_empty, DataState};

/// Known Activity event families; unknown types remain neutral.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityEventKind {
    /// `PushEvent`.
    Push,
    /// `WatchEvent`.
    Watch,
    /// `IssuesEvent`.
    Issues,
    /// `PullRequestEvent`.
    PullRequest,
    /// `CreateEvent`.
    Create,
    /// `DeleteEvent`.
    Delete,
    /// `ForkEvent`.
    Fork,
    /// `ReleaseEvent`.
    Release,
    /// `IssueCommentEvent`.
    IssueComment,
    /// `PullRequestReviewEvent`.
    PullRequestReview,
    /// `PullRequestReviewCommentEvent`.
    PullRequestReviewComment,
    /// `CommitCommentEvent`.
    CommitComment,
    /// `MemberEvent`.
    Member,
    /// `PublicEvent`.
    Public,
    /// `GollumEvent`.
    Gollum,
    /// `SponsorshipEvent`.
    Sponsorship,
    /// Unknown future event type.
    Unknown,
}

impl ActivityEventKind {
    fn from_raw(event_type: &str) -> Self {
        match event_type.trim() {
            "PushEvent" => Self::Push,
            "WatchEvent" => Self::Watch,
            "IssuesEvent" => Self::Issues,
            "PullRequestEvent" => Self::PullRequest,
            "CreateEvent" => Self::Create,
            "DeleteEvent" => Self::Delete,
            "ForkEvent" => Self::Fork,
            "ReleaseEvent" => Self::Release,
            "IssueCommentEvent" => Self::IssueComment,
            "PullRequestReviewEvent" => Self::PullRequestReview,
            "PullRequestReviewCommentEvent" => Self::PullRequestReviewComment,
            "CommitCommentEvent" => Self::CommitComment,
            "MemberEvent" => Self::Member,
            "PublicEvent" => Self::Public,
            "GollumEvent" => Self::Gollum,
            "SponsorshipEvent" => Self::Sponsorship,
            _ => Self::Unknown,
        }
    }
}

/// Normalized event payload details (all optional; no synthesis).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventDetails {
    /// Action (`opened`, `closed`, ...).
    pub action: Option<String>,
    /// Git ref/branch/tag name when present.
    pub ref_name: Option<String>,
    /// Ref type (`branch`, `tag`, `repository`) when present.
    pub ref_type: Option<String>,
    /// Number of commits in a push (`size`), when present.
    pub commit_count: Option<u64>,
    /// Issue/PR number when present.
    pub number: Option<u64>,
    /// Issue/PR/release/fork title when present.
    pub title: Option<String>,
    /// State string when present (raw).
    pub state: Option<String>,
    /// Merged flag when present.
    pub merged: Option<bool>,
    /// Release tag name when present.
    pub tag_name: Option<String>,
    /// Release name when present.
    pub release_name: Option<String>,
    /// Target HTML URL only when explicitly present in API payload.
    pub html_url: Option<String>,
}

/// Mapped Activity event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEventView {
    /// Stable event id.
    pub id: String,
    /// Raw event type preserved verbatim.
    pub event_type: String,
    /// Known/unknown event family.
    pub kind: ActivityEventKind,
    /// Actor login.
    pub actor_login: Option<String>,
    /// Repository full name.
    pub repository_name: Option<String>,
    /// Repository numeric id, when non-zero.
    pub repository_id: Option<u64>,
    /// Repository API URL as provided.
    pub repository_api_url: Option<String>,
    /// Event creation timestamp (raw RFC 3339).
    pub occurred_at: Option<String>,
    /// Public flag.
    pub public: Option<bool>,
    /// Primary target URL only when GitHub provides one in the payload.
    pub html_url: Option<String>,
    /// Normalized payload details.
    pub details: EventDetails,
}

/// Map a GitHub event DTO without guessing types, links or timestamps.
pub fn map_event(event: &GitHubEvent) -> ActivityEventView {
    let event_type = event.event_type.trim().to_string();
    let kind = ActivityEventKind::from_raw(&event_type);
    let mut details = EventDetails::default();
    let payload = &event.payload;

    match kind {
        ActivityEventKind::Push => {
            details.ref_name = non_empty(json_str(payload, &["ref"]));
            details.ref_type = non_empty(json_str(payload, &["ref_type"]));
            details.commit_count = json_u64(payload, &["size"]);
        }
        ActivityEventKind::Create | ActivityEventKind::Delete => {
            details.ref_name = non_empty(json_str(payload, &["ref"]));
            details.ref_type = non_empty(json_str(payload, &["ref_type"]));
        }
        ActivityEventKind::Watch | ActivityEventKind::Public => {
            details.action = non_empty(json_str(payload, &["action"]));
        }
        ActivityEventKind::Issues => {
            details.action = non_empty(json_str(payload, &["action"]));
            details.number = json_u64(payload, &["issue", "number"]);
            details.title = non_empty(json_str(payload, &["issue", "title"]));
            details.state = non_empty(json_str(payload, &["issue", "state"]));
            details.html_url = non_empty(json_str(payload, &["issue", "html_url"]));
        }
        ActivityEventKind::PullRequest => {
            details.action = non_empty(json_str(payload, &["action"]));
            details.number = json_u64(payload, &["pull_request", "number"]);
            details.title = non_empty(json_str(payload, &["pull_request", "title"]));
            details.state = non_empty(json_str(payload, &["pull_request", "state"]));
            details.merged = json_bool(payload, &["pull_request", "merged"]);
            details.html_url = non_empty(json_str(payload, &["pull_request", "html_url"]));
        }
        ActivityEventKind::IssueComment => {
            details.action = non_empty(json_str(payload, &["action"]));
            details.number = json_u64(payload, &["issue", "number"]);
            details.title = non_empty(json_str(payload, &["issue", "title"]));
            details.state = non_empty(json_str(payload, &["issue", "state"]));
            details.html_url = non_empty(json_str(payload, &["comment", "html_url"]))
                .or_else(|| non_empty(json_str(payload, &["issue", "html_url"])));
        }
        ActivityEventKind::PullRequestReview | ActivityEventKind::PullRequestReviewComment => {
            details.action = non_empty(json_str(payload, &["action"]));
            details.number = json_u64(payload, &["pull_request", "number"]);
            details.title = non_empty(json_str(payload, &["pull_request", "title"]));
            details.state = non_empty(json_str(payload, &["pull_request", "state"]))
                .or_else(|| non_empty(json_str(payload, &["review", "state"])));
            details.html_url = non_empty(json_str(payload, &["comment", "html_url"]))
                .or_else(|| non_empty(json_str(payload, &["pull_request", "html_url"])));
        }
        ActivityEventKind::CommitComment => {
            details.action = non_empty(json_str(payload, &["action"]));
            details.html_url = non_empty(json_str(payload, &["comment", "html_url"]));
        }
        ActivityEventKind::Release => {
            details.action = non_empty(json_str(payload, &["action"]));
            details.tag_name = non_empty(json_str(payload, &["release", "tag_name"]));
            details.release_name = non_empty(json_str(payload, &["release", "name"]));
            details.html_url = non_empty(json_str(payload, &["release", "html_url"]));
        }
        ActivityEventKind::Fork => {
            details.title = non_empty(json_str(payload, &["forkee", "full_name"]));
            details.html_url = non_empty(json_str(payload, &["forkee", "html_url"]));
        }
        ActivityEventKind::Member | ActivityEventKind::Gollum | ActivityEventKind::Sponsorship => {
            details.action = non_empty(json_str(payload, &["action"]));
        }
        ActivityEventKind::Unknown => {}
    }

    let occurred_at = non_empty(event.created_at.as_deref());
    let html_url = details.html_url.clone();

    ActivityEventView {
        id: event.id.trim().to_string(),
        event_type,
        kind,
        actor_login: non_empty(Some(event.actor.login.as_str())),
        repository_name: non_empty(Some(event.repo.name.as_str())),
        repository_id: (event.repo.id > 0).then_some(event.repo.id),
        repository_api_url: non_empty(event.repo.url.as_deref()),
        occurred_at,
        public: event.public,
        html_url,
        details,
    }
}

/// Map events preserving API order and deduplicating non-empty event ids.
pub fn map_events(events: &[GitHubEvent]) -> Vec<ActivityEventView> {
    let mut seen = HashSet::new();
    let mut mapped = Vec::new();
    for event in events {
        let view = map_event(event);
        if !view.id.is_empty() && !seen.insert(view.id.clone()) {
            continue;
        }
        mapped.push(view);
    }
    mapped
}

/// Contribution level with unknown/missing preservation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContributionLevelView {
    /// No contributions.
    None,
    /// First quartile.
    FirstQuartile,
    /// Second quartile.
    SecondQuartile,
    /// Third quartile.
    ThirdQuartile,
    /// Fourth quartile.
    FourthQuartile,
    /// Unknown future level (neutral).
    Unknown,
    /// Level was absent in the payload.
    Missing,
}

impl ContributionLevelView {
    fn from_api(level: Option<ApiContributionLevel>) -> Self {
        match level {
            Some(ApiContributionLevel::None) => Self::None,
            Some(ApiContributionLevel::FirstQuartile) => Self::FirstQuartile,
            Some(ApiContributionLevel::SecondQuartile) => Self::SecondQuartile,
            Some(ApiContributionLevel::ThirdQuartile) => Self::ThirdQuartile,
            Some(ApiContributionLevel::FourthQuartile) => Self::FourthQuartile,
            Some(ApiContributionLevel::Unknown) => Self::Unknown,
            None => Self::Missing,
        }
    }
}

/// Mapped contribution day.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionDayView {
    /// Day date (`YYYY-MM-DD`) when present.
    pub date: Option<String>,
    /// Contribution count from the API payload (never synthesized).
    pub contribution_count: u64,
    /// Contribution level with unknown/missing preservation.
    pub level: ContributionLevelView,
}

/// Mapped contribution week.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionWeekView {
    /// Days in the week.
    pub days: Vec<ContributionDayView>,
}

/// Mapped GraphQL contributions; counts stay separate from Activity events.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContributionsView {
    /// Viewer login.
    pub viewer_login: Option<String>,
    /// Total contributions; `None` when the calendar is absent/empty.
    pub total_contributions: Option<u64>,
    /// Mapped weeks/days.
    pub weeks: Vec<ContributionWeekView>,
    /// Available contribution years.
    pub contribution_years: Vec<i32>,
    /// Restricted contributions flag (`None` = not provided).
    pub has_any_restricted_contributions: Option<bool>,
    /// Earliest restricted contribution date.
    pub earliest_restricted_contribution_date: Option<String>,
    /// Latest restricted contribution date.
    pub latest_restricted_contribution_date: Option<String>,
    /// Data completeness (`Partial` for GraphQL errors, restricted or
    /// missing calendar/flag data; `NoData` for an empty absent calendar).
    pub state: DataState,
}

impl ContributionsView {
    /// Unavailable/error state with no synthesized values.
    pub fn unavailable() -> Self {
        Self {
            viewer_login: None,
            total_contributions: None,
            weeks: Vec::new(),
            contribution_years: Vec::new(),
            has_any_restricted_contributions: None,
            earliest_restricted_contribution_date: None,
            latest_restricted_contribution_date: None,
            state: DataState::Unavailable,
        }
    }
}

/// Map contributions data, flagging partial responses/restricted counts.
pub fn map_contributions(data: &ContributionsData, partial_response: bool) -> ContributionsView {
    let collection = &data.viewer.contributions_collection;
    let calendar = &collection.contribution_calendar;
    let weeks: Vec<ContributionWeekView> = calendar
        .weeks
        .iter()
        .map(|week| ContributionWeekView {
            days: week
                .contribution_days
                .iter()
                .map(|day| ContributionDayView {
                    date: non_empty(Some(day.date.as_str())),
                    contribution_count: day.contribution_count,
                    level: ContributionLevelView::from_api(day.contribution_level),
                })
                .collect(),
        })
        .collect();
    let weeks_have_days = weeks.iter().any(|week| !week.days.is_empty());
    let total_contributions = if !weeks_have_days && calendar.total_contributions == 0 {
        None
    } else {
        Some(calendar.total_contributions)
    };
    let earliest_restricted_contribution_date =
        non_empty(collection.earliest_restricted_contribution_date.as_deref());
    let latest_restricted_contribution_date =
        non_empty(collection.latest_restricted_contribution_date.as_deref());
    let restricted_declared = collection.has_any_restricted_contributions == Some(true)
        || earliest_restricted_contribution_date.is_some()
        || latest_restricted_contribution_date.is_some();
    let restricted_unknown = collection.has_any_restricted_contributions.is_none();

    let state = if partial_response || restricted_declared || restricted_unknown {
        DataState::Partial
    } else if total_contributions.is_none() {
        DataState::NoData
    } else if !weeks_have_days {
        DataState::Partial
    } else {
        DataState::Available
    };

    ContributionsView {
        viewer_login: non_empty(data.viewer.login.as_deref()),
        total_contributions,
        weeks,
        contribution_years: collection.contribution_years.clone(),
        has_any_restricted_contributions: collection.has_any_restricted_contributions,
        earliest_restricted_contribution_date,
        latest_restricted_contribution_date,
        state,
    }
}

/// Map a GraphQL outcome without treating a partial response as complete.
pub fn map_contributions_outcome(outcome: &GraphQlOutcome<ContributionsData>) -> ContributionsView {
    match outcome {
        GraphQlOutcome::Complete { data, .. } => map_contributions(data, false),
        GraphQlOutcome::Partial {
            data: Some(data), ..
        } => map_contributions(data, true),
        GraphQlOutcome::Partial { data: None, .. } => ContributionsView::unavailable(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_api_client::{
        ContributionCalendar, ContributionDay, ContributionLevel, ContributionWeek,
        ContributionsCollection, EventActor, EventRepo, Viewer,
    };
    use serde_json::json;

    fn event(id: &str, event_type: &str, payload: serde_json::Value) -> GitHubEvent {
        GitHubEvent {
            id: id.to_string(),
            event_type: event_type.to_string(),
            actor: EventActor {
                id: 7,
                login: "octocat".to_string(),
                display_login: None,
                avatar_url: None,
            },
            repo: EventRepo {
                id: 10,
                name: "octocat/hello".to_string(),
                url: Some("https://api.github.com/repos/octocat/hello".to_string()),
            },
            payload,
            public: Some(true),
            created_at: Some("2023-11-14T22:13:20Z".to_string()),
            org: None,
        }
    }

    fn contributions_with(
        total: u64,
        days: Vec<ContributionDay>,
        restricted: Option<bool>,
    ) -> ContributionsData {
        ContributionsData {
            viewer: Viewer {
                login: Some("octocat".to_string()),
                contributions_collection: ContributionsCollection {
                    contribution_calendar: ContributionCalendar {
                        total_contributions: total,
                        weeks: vec![ContributionWeek {
                            contribution_days: days,
                        }],
                    },
                    contribution_years: vec![2026],
                    has_any_restricted_contributions: restricted,
                    earliest_restricted_contribution_date: None,
                    latest_restricted_contribution_date: None,
                },
            },
            rate_limit: None,
        }
    }

    #[test]
    fn events_preserve_unknown_types_and_missing_fields() {
        let mapped = map_event(&event("evt-1", "FutureEvent", json!({"action": "created"})));
        assert_eq!(mapped.kind, ActivityEventKind::Unknown);
        assert_eq!(mapped.event_type, "FutureEvent");
        assert_eq!(mapped.occurred_at.as_deref(), Some("2023-11-14T22:13:20Z"));
        assert_eq!(mapped.html_url, None);
        assert_eq!(mapped.details.action, None);

        let mut missing = event("evt-2", "PushEvent", serde_json::Value::Null);
        missing.created_at = None;
        let mapped = map_event(&missing);
        assert_eq!(mapped.kind, ActivityEventKind::Push);
        assert_eq!(mapped.occurred_at, None);
        assert_eq!(mapped.details.commit_count, None);
        assert_eq!(mapped.html_url, None);
    }

    #[test]
    fn known_event_payloads_extract_only_available_links_and_dedup_ids() {
        let issue_event = event(
            "evt-1",
            "IssuesEvent",
            json!({
                "action": "opened",
                "issue": {
                    "number": 7,
                    "title": "Fix widget",
                    "state": "open",
                    "html_url": "https://github.com/octocat/hello/issues/7"
                }
            }),
        );
        let duplicate = issue_event.clone();
        let mapped = map_events(&[issue_event, duplicate]);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].details.number, Some(7));
        assert_eq!(
            mapped[0].html_url.as_deref(),
            Some("https://github.com/octocat/hello/issues/7")
        );
        assert_eq!(mapped[0].details.action.as_deref(), Some("opened"));
    }

    #[test]
    fn contributions_keep_unknown_levels_and_never_mix_with_events() {
        let data = contributions_with(
            1,
            vec![ContributionDay {
                date: "2026-12-30".to_string(),
                contribution_count: 1,
                contribution_level: Some(ContributionLevel::Unknown),
            }],
            Some(false),
        );
        let mapped = map_contributions(&data, false);
        assert_eq!(mapped.state, DataState::Available);
        assert_eq!(mapped.total_contributions, Some(1));
        assert_eq!(
            mapped.weeks[0].days[0].level,
            ContributionLevelView::Unknown
        );

        let missing_level = contributions_with(
            0,
            vec![ContributionDay {
                date: "2026-12-30".to_string(),
                contribution_count: 0,
                contribution_level: None,
            }],
            Some(false),
        );
        let mapped = map_contributions(&missing_level, false);
        assert_eq!(mapped.total_contributions, Some(0));
        assert_eq!(
            mapped.weeks[0].days[0].level,
            ContributionLevelView::Missing
        );
    }

    #[test]
    fn empty_calendar_is_no_data_and_restricted_or_partial_is_partial() {
        let empty = ContributionsData {
            viewer: Viewer {
                login: Some("octocat".to_string()),
                contributions_collection: ContributionsCollection {
                    contribution_calendar: ContributionCalendar::default(),
                    contribution_years: vec![],
                    has_any_restricted_contributions: Some(false),
                    earliest_restricted_contribution_date: None,
                    latest_restricted_contribution_date: None,
                },
            },
            rate_limit: None,
        };
        let mapped = map_contributions(&empty, false);
        assert_eq!(mapped.state, DataState::NoData);
        assert_eq!(mapped.total_contributions, None);

        let mut empty_restricted = empty.clone();
        empty_restricted
            .viewer
            .contributions_collection
            .has_any_restricted_contributions = Some(true);
        let mapped = map_contributions(&empty_restricted, false);
        assert_eq!(mapped.state, DataState::Partial);
        assert_eq!(mapped.total_contributions, None);

        let mut empty_restricted_unknown = empty.clone();
        empty_restricted_unknown
            .viewer
            .contributions_collection
            .has_any_restricted_contributions = None;
        let mapped = map_contributions(&empty_restricted_unknown, false);
        assert_eq!(mapped.state, DataState::Partial);

        let mapped = map_contributions(&empty, true);
        assert_eq!(mapped.state, DataState::Partial);

        let restricted = contributions_with(
            3,
            vec![ContributionDay {
                date: "2026-12-30".to_string(),
                contribution_count: 3,
                contribution_level: Some(ContributionLevel::FirstQuartile),
            }],
            Some(true),
        );
        let mapped = map_contributions(&restricted, false);
        assert_eq!(mapped.state, DataState::Partial);
        assert_eq!(mapped.total_contributions, Some(3));

        let partial_outcome = GraphQlOutcome::Partial {
            data: Some(restricted.clone()),
            errors: vec![],
            rate_limit: None,
        };
        let mapped = map_contributions_outcome(&partial_outcome);
        assert_eq!(mapped.state, DataState::Partial);

        let no_data_outcome: GraphQlOutcome<ContributionsData> = GraphQlOutcome::Partial {
            data: None,
            errors: vec![],
            rate_limit: None,
        };
        assert_eq!(
            map_contributions_outcome(&no_data_outcome).state,
            DataState::Unavailable
        );
    }
}

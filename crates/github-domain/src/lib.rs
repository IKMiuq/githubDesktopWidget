//! Runtime-agnostic domain mapping for GitHub Desktop Widget (Vikunja #17).
//!
//! # Scope
//!
//! Pure mapping from the read-only `github-api-client` (#14) DTOs into domain
//! views used by Activity, Tasks/TaskUI and Profile:
//!
//! - profile and GitHub App installation availability;
//! - repositories with reliable last-activity extraction and personal/org
//!   classification;
//! - organization Projects v2, field definitions, item content types,
//!   archived items, status and priority mapping;
//! - Issues and Pull Requests kept strictly separate (including `/issues`
//!   items carrying the `pull_request` marker), with PR lifecycle and review
//!   states;
//! - Activity events and GraphQL contributions mapped without mixing
//!   contribution counts with event counts;
//! - project/issue summaries with separate Issue/PR/Draft counters, progress
//!   only when every real Issue has an unambiguous `OPEN`/`CLOSED` state,
//!   reliable-only overdue dates, 24 h/72 h freshness thresholds and
//!   `priority -> last activity` task sorting.
//!
//! # Boundaries
//!
//! - No I/O, no network, no SQLite, no Tauri/Svelte and no tokens/secrets.
//! - Reuses the merged #14 DTOs directly; does not wrap the API client,
//!   scheduler or cache layers. Persistence models remain in
//!   `src-tauri/src/cache` (#15) and are not duplicated here.
//! - Missing, null and partial fields stay `None`/`Missing`/`Partial`: the
//!   mapping never substitutes zeroes, invented timestamps or fake data.
//!   Unknown status/enum values are preserved verbatim and are never treated
//!   as completed/merged/closed.
//! - All tests and fixtures are synthetic; live GitHub checks remain
//!   `PENDING-LIVE` per PRD §14.5.

#![forbid(unsafe_code)]

mod activity;
mod common;
mod issue;
mod priority;
mod profile;
mod project;
mod pull_request;
mod repository;
mod summary;

pub use activity::{
    map_contributions, map_contributions_outcome, map_event, map_events, ActivityEventKind,
    ActivityEventView, ContributionDayView, ContributionLevelView, ContributionWeekView,
    ContributionsView, EventDetails,
};
pub use common::{
    contains_login, evaluate_freshness, max_timestamp, parse_calendar_date, parse_timestamp,
    AccountType, AccountTypeKind, DataState, Freshness, INACTIVE_THRESHOLD_HOURS,
    NEW_THRESHOLD_HOURS,
};
pub use issue::{
    is_pull_request_item, map_issue, map_issue_list, IssueListMapping, IssueState, IssueView,
};
pub use priority::{
    is_priority_field_name, merge_priorities, parse_priority_value, priority_from_issue_fields,
    priority_from_project_fields, PriorityLevel, PriorityMapping, PriorityState,
};
pub use profile::{
    map_installation, map_installations, map_profile, InstallationOverview, InstallationView,
    ProfileView, RepositorySelection,
};
pub use project::{
    map_project, map_project_field, map_project_item, map_project_items, ProjectFieldCatalog,
    ProjectFieldOptionView, ProjectFieldView, ProjectItemFieldView, ProjectItemKind,
    ProjectItemView, ProjectState, ProjectView,
};
pub use pull_request::{
    map_pull_request, map_pull_request_from_issue_item, AttentionState, PullRequestLifecycle,
    PullRequestView, ReviewDecision, ReviewState, ReviewSummary, ReviewView,
};
pub use repository::{
    map_repository, sort_repositories_by_activity, RepositoryPermissionsView, RepositoryView,
    RepositoryVisibility, RepositoryWorkspace,
};
pub use summary::{
    group_issues_by_projects, summarize_issue_set, summarize_project, IssueMetrics, IssueProgress,
    ProjectIssueGroup, ProjectIssueGrouping, ProjectSummary,
};

/// Deterministic task ordering (`priority -> last activity -> created_at
/// descending -> node id ascending`).
///
/// The key is intentionally decoupled from concrete entity types so #19 can
/// order Issues and Pull Requests with project-item priorities using the
/// same rules.
#[derive(Debug, Clone, Copy)]
pub struct TaskSortKey<'a> {
    /// Priority mapping (`Unknown`/`Missing`/`Ambiguous` sort last).
    pub priority: &'a PriorityMapping,
    /// Reliable last-activity timestamp (RFC 3339), if available.
    pub last_activity_at: Option<&'a str>,
    /// Creation timestamp (RFC 3339), if available.
    pub created_at: Option<&'a str>,
    /// Stable GitHub node id, if available.
    pub node_id: Option<&'a str>,
}

/// Compare two task sort keys according to PRD FR-TASKUI-6.
pub fn compare_task_order(a: &TaskSortKey<'_>, b: &TaskSortKey<'_>) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    a.priority
        .sort_rank()
        .cmp(&b.priority.sort_rank())
        .then_with(|| compare_optional_timestamp_desc(a.last_activity_at, b.last_activity_at))
        .then_with(|| compare_optional_timestamp_desc(a.created_at, b.created_at))
        .then_with(|| match (a.node_id, b.node_id) {
            (Some(left), Some(right)) => left.cmp(right),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        })
}

fn compare_optional_timestamp_desc(left: Option<&str>, right: Option<&str>) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let left = parse_timestamp(left);
    let right = parse_timestamp(right);
    match (left, right) {
        (Some(left), Some(right)) => right.cmp(&left),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => Ordering::Equal,
    }
}

/// Sort Issues in place using the default task order.
///
/// `is_new` is a visual marker only and never changes the order.
pub fn sort_issues(issues: &mut [IssueView]) {
    issues.sort_by(|left, right| compare_task_order(&left.sort_key(), &right.sort_key()));
}

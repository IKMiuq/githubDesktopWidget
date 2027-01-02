use std::collections::HashSet;
use std::time::SystemTime;

use github_api_client::Issue;
use serde::{Deserialize, Serialize};

use crate::common::{
    canonical_date, contains_login, evaluate_freshness, max_timestamp, non_empty,
    parse_calendar_date, Freshness,
};
use crate::priority::{priority_from_issue_fields, PriorityMapping};
use crate::pull_request::{map_pull_request_from_issue_item, PullRequestView};
use crate::TaskSortKey;

/// Issue state (`OPEN`/`CLOSED` in GitHub terms) with unknown preservation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "raw", rename_all = "snake_case")]
pub enum IssueState {
    /// Open issue.
    Open,
    /// Closed issue.
    Closed,
    /// Unknown future state, preserved verbatim; never treated as completed.
    Unknown(String),
    /// State missing/empty; never treated as completed.
    Missing,
}

impl IssueState {
    /// Classify a raw GitHub issue state.
    pub fn from_raw(raw: &str) -> Self {
        match non_empty(Some(raw)) {
            Some(value) if value.eq_ignore_ascii_case("open") => Self::Open,
            Some(value) if value.eq_ignore_ascii_case("closed") => Self::Closed,
            Some(value) => Self::Unknown(value),
            None => Self::Missing,
        }
    }

    /// True only for a reliably recognized open state.
    pub fn is_reliably_open(&self) -> bool {
        matches!(self, Self::Open)
    }

    /// True only for a reliably recognized closed state.
    pub fn is_reliably_closed(&self) -> bool {
        matches!(self, Self::Closed)
    }

    /// True when the state is unambiguously `OPEN` or `CLOSED`.
    pub fn is_unambiguous(&self) -> bool {
        matches!(self, Self::Open | Self::Closed)
    }
}

/// Mapped Issue (never a pull request).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueView {
    /// Numeric issue id.
    pub id: u64,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// Issue number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Body.
    pub body: Option<String>,
    /// State with unknown preservation.
    pub state: IssueState,
    /// Raw state reason (`completed`, `not_planned`, ...).
    pub state_reason: Option<String>,
    /// Author login.
    pub author_login: Option<String>,
    /// Assignee logins.
    pub assignees: Vec<String>,
    /// Label names.
    pub labels: Vec<String>,
    /// Milestone title.
    pub milestone_title: Option<String>,
    /// Reliable due date (`YYYY-MM-DD`) from a parseable milestone `due_on`.
    pub due_date: Option<String>,
    /// Comment counter.
    pub comments_count: Option<u64>,
    /// Locked flag.
    pub locked: Option<bool>,
    /// HTML URL only as provided by the API.
    pub html_url: Option<String>,
    /// Repository API URL.
    pub repository_url: Option<String>,
    /// Creation timestamp (raw RFC 3339).
    pub created_at: Option<String>,
    /// Update timestamp (raw RFC 3339).
    pub updated_at: Option<String>,
    /// Closed timestamp (raw RFC 3339).
    pub closed_at: Option<String>,
    /// Reliable last activity (`updated_at`/`closed_at`); never invented from
    /// `created_at`.
    pub last_activity_at: Option<String>,
    /// Whether the viewer is assigned; `None` when viewer is unknown.
    pub assigned_to_viewer: Option<bool>,
    /// Priority from `issue_field_values` (never guessed).
    pub priority: PriorityMapping,
}

impl IssueView {
    /// Stable identity preferring the GitHub node id.
    pub fn dedup_key(&self) -> String {
        if let Some(node_id) = self.node_id.as_deref() {
            if !node_id.trim().is_empty() {
                return node_id.trim().to_string();
            }
        }
        if self.id > 0 {
            return format!("id:{}", self.id);
        }
        if let (Some(repository_url), true) = (self.repository_url.as_deref(), self.number > 0) {
            if !repository_url.trim().is_empty() {
                return format!("{}#{}", repository_url.trim(), self.number);
            }
        }
        if let Some(html_url) = self.html_url.as_deref() {
            if !html_url.trim().is_empty() {
                return html_url.trim().to_string();
            }
        }
        format!("title:{}#{}", self.title.trim(), self.number)
    }

    /// Freshness thresholds evaluated at `now`.
    pub fn freshness(&self, now: SystemTime) -> Freshness {
        evaluate_freshness(
            self.created_at.as_deref(),
            self.last_activity_at.as_deref(),
            now,
        )
    }

    /// Default task sort key using this Issue's mapped priority.
    pub fn sort_key(&self) -> TaskSortKey<'_> {
        TaskSortKey {
            priority: &self.priority,
            last_activity_at: self.last_activity_at.as_deref(),
            created_at: self.created_at.as_deref(),
            node_id: self.node_id.as_deref(),
        }
    }
}

/// True when an `/issues` item actually represents a pull request.
pub fn is_pull_request_item(issue: &Issue) -> bool {
    issue.pull_request.is_some()
}

/// Map an Issue DTO, returning `None` for PR-marked `/issues` items so Issues
/// and Pull Requests stay strictly separate.
pub fn map_issue(issue: &Issue, viewer_login: Option<&str>) -> Option<IssueView> {
    if issue.pull_request.is_some() {
        return None;
    }
    Some(map_issue_unchecked(issue, viewer_login))
}

pub(crate) fn map_issue_unchecked(issue: &Issue, viewer_login: Option<&str>) -> IssueView {
    let assignees = issue
        .assignees
        .iter()
        .filter_map(|user| non_empty(Some(user.login.as_str())))
        .collect::<Vec<_>>();
    let labels = issue
        .labels
        .iter()
        .filter_map(|label| non_empty(Some(label.name.as_str())))
        .collect::<Vec<_>>();
    let created_at = non_empty(issue.created_at.as_deref());
    let updated_at = non_empty(issue.updated_at.as_deref());
    let closed_at = non_empty(issue.closed_at.as_deref());
    let last_activity_at = max_timestamp(&[updated_at.as_deref(), closed_at.as_deref()]);
    let due_date = issue
        .milestone
        .as_ref()
        .and_then(|milestone| milestone.due_on.as_deref())
        .and_then(parse_calendar_date)
        .map(canonical_date);
    let assigned_to_viewer = contains_login(&assignees, viewer_login);

    IssueView {
        id: issue.id,
        node_id: non_empty(issue.node_id.as_deref()),
        number: issue.number,
        title: issue.title.trim().to_string(),
        body: non_empty(issue.body.as_deref()),
        state: IssueState::from_raw(&issue.state),
        state_reason: non_empty(issue.state_reason.as_deref()),
        author_login: issue
            .user
            .as_ref()
            .and_then(|user| non_empty(Some(user.login.as_str()))),
        assignees,
        labels,
        milestone_title: issue
            .milestone
            .as_ref()
            .and_then(|milestone| non_empty(milestone.title.as_deref())),
        due_date,
        comments_count: issue.comments,
        locked: issue.locked,
        html_url: non_empty(issue.html_url.as_deref()),
        repository_url: non_empty(issue.repository_url.as_deref()),
        created_at,
        updated_at,
        closed_at,
        last_activity_at,
        assigned_to_viewer,
        priority: priority_from_issue_fields(&issue.issue_field_values),
    }
}

/// `/issues` mapping split into real Issues and Pull Requests.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueListMapping {
    /// Real Issues (PR-marked items excluded), deduplicated by node id.
    pub issues: Vec<IssueView>,
    /// Pull Requests found in the issues endpoint.
    pub pull_requests: Vec<PullRequestView>,
}

/// Map a repository/org issue list, keeping Issues and PRs strictly separate
/// and deduplicating each by stable GitHub node id.
pub fn map_issue_list(items: &[Issue], viewer_login: Option<&str>) -> IssueListMapping {
    let mut seen_issues = HashSet::new();
    let mut seen_pull_requests = HashSet::new();
    let mut issues = Vec::new();
    let mut pull_requests = Vec::new();

    for item in items {
        if let Some(pull_request) = map_pull_request_from_issue_item(item, viewer_login) {
            let key = pull_request.dedup_key();
            if seen_pull_requests.insert(key) {
                pull_requests.push(pull_request);
            }
        } else if let Some(issue) = map_issue(item, viewer_login) {
            let key = issue.dedup_key();
            if seen_issues.insert(key) {
                issues.push(issue);
            }
        }
    }

    IssueListMapping {
        issues,
        pull_requests,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_api_client::{IssuePullRequestLink, Label, Milestone, SimpleUser};
    use serde_json::json;

    fn issue(id: u64, number: u64, title: &str, state: &str) -> Issue {
        Issue {
            id,
            node_id: Some(format!("I_{id}")),
            number,
            title: title.to_string(),
            state: state.to_string(),
            html_url: Some(format!("https://github.com/octo/hello/issues/{number}")),
            created_at: Some("2027-01-01T10:00:00Z".to_string()),
            updated_at: Some("2027-01-03T10:00:00Z".to_string()),
            ..Issue::default()
        }
    }

    #[test]
    fn issue_mapping_preserves_unknown_state_and_missing_fields() {
        let mut item = issue(1, 7, "Unknown state", "triaged");
        item.assignees = vec![SimpleUser {
            login: "octocat".to_string(),
            id: 1,
            node_id: None,
            avatar_url: None,
            html_url: None,
            account_type: None,
            site_admin: None,
        }];
        item.labels = vec![Label {
            id: None,
            node_id: None,
            name: "backend".to_string(),
            color: None,
            description: None,
        }];
        let mapped = map_issue(&item, Some("octocat")).unwrap();
        assert_eq!(mapped.state, IssueState::Unknown("triaged".to_string()));
        assert!(!mapped.state.is_reliably_closed());
        assert_eq!(mapped.assignees, vec!["octocat"]);
        assert_eq!(mapped.labels, vec!["backend"]);
        assert_eq!(mapped.assigned_to_viewer, Some(true));
        assert_eq!(mapped.comments_count, None);
        assert_eq!(mapped.due_date, None);
        assert_eq!(mapped.priority.state, crate::PriorityState::Missing);

        let mut missing = issue(2, 8, "Missing state", "");
        missing.node_id = None;
        missing.id = 0;
        let mapped = map_issue(&missing, None).unwrap();
        assert_eq!(mapped.state, IssueState::Missing);
        assert_eq!(mapped.dedup_key(), "https://github.com/octo/hello/issues/8");
        assert_eq!(mapped.assigned_to_viewer, None);
    }

    #[test]
    fn issue_fields_drive_priority_and_reliable_due_date() {
        let mut item = issue(3, 9, "Priority", "open");
        item.issue_field_values = vec![github_api_client::IssueFieldValue {
            issue_field_id: Some(1),
            issue_field_name: Some("Priority".to_string()),
            data_type: Some("single_select".to_string()),
            value: Some(json!("High")),
            single_select_option: Some(github_api_client::IssueFieldOption {
                id: Some(2),
                name: Some("High".to_string()),
                color: None,
            }),
            ..github_api_client::IssueFieldValue::default()
        }];
        item.milestone = Some(Milestone {
            due_on: Some("2027-01-10T00:00:00Z".to_string()),
            title: Some("M1".to_string()),
            ..Milestone::default()
        });
        let mapped = map_issue(&item, Some("octocat")).unwrap();
        assert_eq!(mapped.priority.level, Some(crate::PriorityLevel::High));
        assert_eq!(mapped.due_date.as_deref(), Some("2027-01-10"));
        assert_eq!(mapped.milestone_title.as_deref(), Some("M1"));
    }

    #[test]
    fn issue_list_splits_pr_markers_and_deduplicates_by_node_id() {
        let real = issue(10, 1, "Real issue", "open");
        let mut duplicate = real.clone();
        duplicate.title = "Duplicate".to_string();
        let mut pr_item = issue(20, 2, "PR item", "closed");
        pr_item.pull_request = Some(IssuePullRequestLink {
            url: Some("https://api.github.com/repos/octo/hello/pulls/2".to_string()),
            html_url: Some("https://github.com/octo/hello/pull/2".to_string()),
            merged_at: Some("2027-01-04T10:00:00Z".to_string()),
        });
        let pr_duplicate = pr_item.clone();

        let mapping = map_issue_list(&[real, duplicate, pr_item, pr_duplicate], None);
        assert_eq!(mapping.issues.len(), 1);
        assert_eq!(mapping.issues[0].title, "Real issue");
        assert_eq!(mapping.pull_requests.len(), 1);
        assert_eq!(
            mapping.pull_requests[0].lifecycle,
            crate::PullRequestLifecycle::Merged
        );
        assert!(is_pull_request_item(&Issue {
            pull_request: Some(IssuePullRequestLink::default()),
            ..Issue::default()
        }));
    }
}

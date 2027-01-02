use std::collections::{HashMap, HashSet};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use time::Date;

use crate::common::{parse_calendar_date, utc_date, DataState};
use crate::issue::{IssueState, IssueView};
use crate::project::{ProjectItemKind, ProjectItemView, ProjectView};

/// Issue progress computed only when every real Issue state is unambiguous.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueProgress {
    /// Closed real Issues.
    pub closed: u64,
    /// Total real Issues in scope.
    pub total: u64,
    /// `closed / total * 100`.
    pub percent: f64,
}

/// Issue counters and progress (Issues only; PRs/Drafts excluded).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IssueMetrics {
    /// Total deduplicated real Issues.
    pub total_issues: u64,
    /// Open Issues (`None` unless all real Issues have an unambiguous state).
    pub open_issues: Option<u64>,
    /// Closed Issues (`None` unless all real Issues have an unambiguous state).
    pub closed_issues: Option<u64>,
    /// Issues assigned to the viewer (`None` when assignee/viewer data is
    /// unavailable).
    pub assigned_to_me: Option<u64>,
    /// Overdue open Issues (`None` when no reliable due dates exist or state
    /// is ambiguous).
    pub overdue_issues: Option<u64>,
    /// Progress (`None` when there are no real Issues or any state is
    /// unknown/missing).
    pub progress: Option<IssueProgress>,
    /// Availability of Issue state/scope data.
    pub issue_data_state: DataState,
}

/// Project summary with separate Issue/PR/Draft/unknown counters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectSummary {
    /// Issue metrics (real Issues only).
    pub issues: IssueMetrics,
    /// Pull Request items counted separately from Issue metrics.
    pub pull_requests: u64,
    /// Draft Issue items counted separately from Issue metrics.
    pub draft_issues: u64,
    /// Items with unknown/missing content type, counted separately.
    pub unknown_items: u64,
    /// Items marked with `archived_at`, reported separately.
    pub archived_items: u64,
}

/// One project group with deduplicated Issue keys.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectIssueGroup {
    /// Project identity.
    pub project_id: String,
    /// Deduplicated Issue keys (node id preferred).
    pub issue_keys: Vec<String>,
    /// Number of unique Issues in this project.
    pub issue_count: u64,
}

/// Issues grouped by displayed projects plus the "No project" group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectIssueGrouping {
    /// Groups for displayed (non-closed) projects in input order.
    pub projects: Vec<ProjectIssueGroup>,
    /// Deduplicated Issues not present in any displayed project.
    pub without_project: Vec<String>,
}

struct IssueInput {
    state: IssueState,
    assigned_to_viewer: Option<bool>,
    due_date: Option<String>,
}

fn compute_metrics(inputs: &[IssueInput], now: SystemTime) -> IssueMetrics {
    let total_issues = inputs.len() as u64;
    let all_known_states = inputs.iter().all(|input| input.state.is_unambiguous());
    let open_count = inputs
        .iter()
        .filter(|input| input.state.is_reliably_open())
        .count() as u64;
    let closed_count = inputs
        .iter()
        .filter(|input| input.state.is_reliably_closed())
        .count() as u64;
    let (open_issues, closed_issues) = if all_known_states {
        (Some(open_count), Some(closed_count))
    } else {
        (None, None)
    };
    let progress = if total_issues > 0 && all_known_states {
        Some(IssueProgress {
            closed: closed_count,
            total: total_issues,
            percent: closed_count as f64 * 100.0 / total_issues as f64,
        })
    } else {
        None
    };

    let assigned_to_me = if inputs.is_empty() {
        Some(0)
    } else if inputs
        .iter()
        .any(|input| input.assigned_to_viewer.is_none())
    {
        None
    } else {
        Some(
            inputs
                .iter()
                .filter(|input| input.assigned_to_viewer == Some(true))
                .count() as u64,
        )
    };

    let today = utc_date(now);
    let due_dates: Vec<Option<Date>> = inputs
        .iter()
        .map(|input| input.due_date.as_deref().and_then(parse_calendar_date))
        .collect();
    let has_reliable_due_date = due_dates.iter().any(Option::is_some);
    let overdue_issues = match (has_reliable_due_date && all_known_states, today) {
        (true, Some(today)) => Some(
            inputs
                .iter()
                .zip(due_dates.iter())
                .filter(|(input, due_date)| {
                    input.state.is_reliably_open()
                        && due_date.is_some_and(|due_date| due_date < today)
                })
                .count() as u64,
        ),
        _ => None,
    };

    let issue_data_state = if inputs.is_empty() || all_known_states {
        DataState::Available
    } else if inputs.iter().any(|input| input.state.is_unambiguous()) {
        DataState::Partial
    } else {
        DataState::NoData
    };

    IssueMetrics {
        total_issues,
        open_issues,
        closed_issues,
        assigned_to_me,
        overdue_issues,
        progress,
        issue_data_state,
    }
}

/// Summarize a deduplicated list of real Issues.
pub fn summarize_issue_set(issues: &[IssueView], now: SystemTime) -> IssueMetrics {
    let mut seen = HashSet::new();
    let mut inputs = Vec::new();
    for issue in issues {
        let key = issue.dedup_key();
        if !seen.insert(key) {
            continue;
        }
        inputs.push(IssueInput {
            state: issue.state.clone(),
            assigned_to_viewer: issue.assigned_to_viewer,
            due_date: issue.due_date.clone(),
        });
    }
    compute_metrics(&inputs, now)
}

/// Summarize a project from its items and any loaded Issue data.
///
/// Prefers externally loaded Issues matched by GitHub node id, falling back
/// to Issue content embedded in the project item. Duplicate Issue items are
/// deduplicated by node id; PRs, Draft Issues and unknown items are counted
/// separately and never enter Issue metrics/progress.
pub fn summarize_project(
    items: &[ProjectItemView],
    issues: &[IssueView],
    now: SystemTime,
) -> ProjectSummary {
    let issue_map: HashMap<String, &IssueView> = issues
        .iter()
        .map(|issue| (issue.dedup_key(), issue))
        .collect();
    let mut seen_issues = HashSet::new();
    let mut seen_pull_requests = HashSet::new();
    let mut seen_drafts = HashSet::new();
    let mut seen_unknowns = HashSet::new();
    let mut issue_inputs = Vec::new();
    let mut pull_requests = 0_u64;
    let mut draft_issues = 0_u64;
    let mut unknown_items = 0_u64;
    let mut archived_items = 0_u64;

    for item in items {
        if item.is_archived {
            archived_items += 1;
        }
        match item.content_type {
            ProjectItemKind::Issue => {
                // Archived Issue items are reported separately and never enter
                // active Issue metrics/progress.
                if item.is_archived {
                    continue;
                }
                let key = item.issue_key();
                if let Some(key) = &key {
                    if !seen_issues.insert(key.clone()) {
                        continue;
                    }
                }
                let resolved = key
                    .as_deref()
                    .and_then(|key| issue_map.get(key).copied())
                    .or(item.embedded_issue.as_deref());
                let input = match resolved {
                    Some(issue) => IssueInput {
                        state: issue.state.clone(),
                        assigned_to_viewer: issue.assigned_to_viewer,
                        due_date: item.due_date.clone().or_else(|| issue.due_date.clone()),
                    },
                    None => IssueInput {
                        state: IssueState::Missing,
                        assigned_to_viewer: None,
                        due_date: item.due_date.clone(),
                    },
                };
                issue_inputs.push(input);
            }
            ProjectItemKind::PullRequest => {
                let key = item
                    .embedded_pull_request
                    .as_ref()
                    .map(|pr| pr.dedup_key())
                    .or_else(|| item.content_node_id.clone())
                    .or_else(|| (!item.id.is_empty()).then(|| format!("item:{}", item.id)));
                if key
                    .as_ref()
                    .is_none_or(|key| seen_pull_requests.insert(key.clone()))
                {
                    pull_requests += 1;
                }
            }
            ProjectItemKind::DraftIssue => {
                let key = item
                    .content_node_id
                    .clone()
                    .or_else(|| (!item.id.is_empty()).then(|| format!("item:{}", item.id)));
                if key
                    .as_ref()
                    .is_none_or(|key| seen_drafts.insert(key.clone()))
                {
                    draft_issues += 1;
                }
            }
            ProjectItemKind::Unknown | ProjectItemKind::Missing => {
                let key = item
                    .content_node_id
                    .clone()
                    .or_else(|| (!item.id.is_empty()).then(|| format!("item:{}", item.id)));
                if key
                    .as_ref()
                    .is_none_or(|key| seen_unknowns.insert(key.clone()))
                {
                    unknown_items += 1;
                }
            }
        }
    }

    let issues = compute_metrics(&issue_inputs, now);
    ProjectSummary {
        issues,
        pull_requests,
        draft_issues,
        unknown_items,
        archived_items,
    }
}

/// Group deduplicated Issues into displayed projects and a "No project"
/// group.
///
/// Closed projects are hidden from the displayed list; an Issue in multiple
/// displayed projects appears in each project group but only once overall.
pub fn group_issues_by_projects(
    projects: &[ProjectView],
    items: &[ProjectItemView],
    issues: &[IssueView],
) -> ProjectIssueGrouping {
    let displayed: Vec<&ProjectView> = projects
        .iter()
        .filter(|project| !project.hidden_by_default && !project.id.is_empty())
        .collect();
    let index_by_id: HashMap<&str, usize> = displayed
        .iter()
        .enumerate()
        .map(|(index, project)| (project.id.as_str(), index))
        .collect();
    let mut groups: Vec<ProjectIssueGroup> = displayed
        .iter()
        .map(|project| ProjectIssueGroup {
            project_id: project.id.clone(),
            issue_keys: Vec::new(),
            issue_count: 0,
        })
        .collect();
    let mut seen_in_group: Vec<HashSet<String>> = vec![HashSet::new(); groups.len()];
    let mut all_project_keys = HashSet::new();

    for item in items {
        if item.is_archived || item.content_type != ProjectItemKind::Issue {
            continue;
        }
        let Some(project_id) = item.project_id.as_deref() else {
            continue;
        };
        let Some(index) = index_by_id.get(project_id).copied() else {
            continue;
        };
        let Some(key) = item.issue_key() else {
            continue;
        };
        if seen_in_group[index].insert(key.clone()) {
            groups[index].issue_keys.push(key.clone());
            groups[index].issue_count += 1;
            all_project_keys.insert(key);
        }
    }

    let mut seen_issues = HashSet::new();
    let mut without_project = Vec::new();
    for issue in issues {
        let key = issue.dedup_key();
        if !seen_issues.insert(key.clone()) {
            continue;
        }
        if !all_project_keys.contains(&key) {
            without_project.push(key);
        }
    }

    ProjectIssueGrouping {
        projects: groups,
        without_project,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::issue::map_issue;
    use crate::project::{map_project, map_project_items};
    use github_api_client::{
        Issue, ProjectV2, ProjectV2ContentType, ProjectV2Field, ProjectV2FieldOption,
        ProjectV2Item, ProjectV2ItemFieldValue, RichText, SimpleUser,
    };
    use serde_json::json;

    fn instant(value: &str) -> SystemTime {
        crate::parse_timestamp(Some(value)).unwrap()
    }

    fn issue_dto(id: u64, number: u64, state: &str) -> Issue {
        Issue {
            id,
            node_id: Some(format!("I_{id}")),
            number,
            title: format!("Issue {id}"),
            state: state.to_string(),
            html_url: Some(format!("https://github.com/octo/hello/issues/{number}")),
            created_at: Some("2027-01-01T10:00:00Z".to_string()),
            updated_at: Some("2027-01-03T10:00:00Z".to_string()),
            ..Issue::default()
        }
    }

    fn item(
        id: u64,
        node_id: &str,
        content_type: Option<ProjectV2ContentType>,
        content: Option<serde_json::Value>,
        _project_id: &str,
    ) -> ProjectV2Item {
        ProjectV2Item {
            id,
            node_id: Some(node_id.to_string()),
            content_type,
            content,
            ..ProjectV2Item::default()
        }
    }

    #[test]
    fn summary_separates_issues_prs_drafts_and_unknowns_and_computes_progress() {
        let issue_open = issue_dto(1, 1, "open");
        let issue_closed = issue_dto(2, 2, "closed");
        let issue_views = vec![
            map_issue(&issue_open, Some("octocat")).unwrap(),
            map_issue(&issue_closed, Some("octocat")).unwrap(),
        ];
        let items = [
            item(
                11,
                "PVTI_1",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
                "PVT_1",
            ),
            // Duplicate item for the same Issue node id: deduplicated.
            item(
                12,
                "PVTI_2",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 2, "node_id": "I_2", "number": 2, "state": "closed"})),
                "PVT_1",
            ),
            item(
                13,
                "PVTI_3",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 99, "node_id": "I_1", "number": 1, "state": "open"})),
                "PVT_1",
            ),
            item(
                14,
                "PVTI_4",
                Some(ProjectV2ContentType::PullRequest),
                Some(json!({"node_id": "PR_1", "number": 4, "state": "open"})),
                "PVT_1",
            ),
            item(
                15,
                "PVTI_5",
                Some(ProjectV2ContentType::DraftIssue),
                Some(json!({"title": "Draft"})),
                "PVT_1",
            ),
            item(
                16,
                "PVTI_6",
                Some(ProjectV2ContentType::Unknown),
                Some(json!({"node_id": "FUTURE_1", "__typename": "FutureThing"})),
                "PVT_1",
            ),
            item(
                17,
                "PVTI_7",
                Some(ProjectV2ContentType::Unknown),
                Some(json!({"node_id": "FUTURE_1", "__typename": "FutureThing"})),
                "PVT_1",
            ),
        ];
        let catalog = crate::ProjectFieldCatalog::default();
        let mut mapped_items: Vec<ProjectItemView> = items
            .iter()
            .map(|item| crate::map_project_item(item, &catalog, Some("PVT_1"), Some("octocat")))
            .collect();
        // Mark one item archived to verify separate reporting.
        mapped_items[0].is_archived = true;
        mapped_items[0].archived_at = Some("2027-01-02T00:00:00Z".to_string());

        let summary =
            summarize_project(&mapped_items, &issue_views, instant("2027-01-15T12:00:00Z"));
        assert_eq!(summary.issues.total_issues, 2);
        assert_eq!(summary.issues.open_issues, Some(1));
        assert_eq!(summary.issues.closed_issues, Some(1));
        let progress = summary.issues.progress.expect("unambiguous progress");
        assert_eq!(progress.closed, 1);
        assert_eq!(progress.total, 2);
        assert!((progress.percent - 50.0).abs() < f64::EPSILON);
        assert_eq!(summary.issues.issue_data_state, DataState::Available);
        assert_eq!(summary.pull_requests, 1);
        assert_eq!(summary.draft_issues, 1);
        assert_eq!(summary.unknown_items, 1);
        assert_eq!(summary.archived_items, 1);
    }

    #[test]
    fn unknown_or_missing_issue_state_hides_progress_and_open_closed() {
        let unknown = issue_dto(3, 3, "triaged");
        let issue_views = vec![map_issue(&unknown, Some("octocat")).unwrap()];
        let items = [item(
            21,
            "PVTI_21",
            Some(ProjectV2ContentType::Issue),
            Some(json!({"id": 3, "node_id": "I_3", "number": 3, "state": "triaged"})),
            "PVT_1",
        )];
        let catalog = crate::ProjectFieldCatalog::default();
        let mapped = items
            .iter()
            .map(|item| crate::map_project_item(item, &catalog, Some("PVT_1"), Some("octocat")))
            .collect::<Vec<_>>();
        let summary = summarize_project(&mapped, &issue_views, instant("2027-01-15T12:00:00Z"));
        assert_eq!(summary.issues.total_issues, 1);
        assert_eq!(summary.issues.open_issues, None);
        assert_eq!(summary.issues.closed_issues, None);
        assert_eq!(summary.issues.progress, None);
        assert_eq!(summary.issues.issue_data_state, DataState::NoData);

        let empty = summarize_project(&[], &[], instant("2027-01-15T12:00:00Z"));
        assert_eq!(empty.issues.total_issues, 0);
        assert_eq!(empty.issues.progress, None);
    }

    #[test]
    fn overdue_counts_only_reliable_open_due_dates() {
        let mut open_overdue = issue_dto(1, 1, "open");
        open_overdue.milestone = Some(github_api_client::Milestone {
            due_on: Some("2027-01-10T00:00:00Z".to_string()),
            ..github_api_client::Milestone::default()
        });
        let mut open_today = issue_dto(2, 2, "open");
        open_today.milestone = Some(github_api_client::Milestone {
            due_on: Some("2027-01-15T00:00:00Z".to_string()),
            ..github_api_client::Milestone::default()
        });
        let mut closed_overdue = issue_dto(3, 3, "closed");
        closed_overdue.milestone = Some(github_api_client::Milestone {
            due_on: Some("2027-01-01T00:00:00Z".to_string()),
            ..github_api_client::Milestone::default()
        });
        let issues = vec![
            map_issue(&open_overdue, None).unwrap(),
            map_issue(&open_today, None).unwrap(),
            map_issue(&closed_overdue, None).unwrap(),
        ];
        let metrics = summarize_issue_set(&issues, instant("2027-01-15T12:00:00Z"));
        assert_eq!(metrics.overdue_issues, Some(1));
        assert_eq!(metrics.total_issues, 3);
        assert_eq!(metrics.open_issues, Some(2));
        assert_eq!(metrics.closed_issues, Some(1));

        let no_dates = vec![map_issue(&issue_dto(4, 4, "open"), None).unwrap()];
        let metrics = summarize_issue_set(&no_dates, instant("2027-01-15T12:00:00Z"));
        assert_eq!(metrics.overdue_issues, None);
    }

    #[test]
    fn grouping_dedups_issues_and_keeps_no_project_separate() {
        let open = ProjectV2 {
            id: 1,
            node_id: Some("PVT_OPEN".to_string()),
            number: 1,
            title: "Open project".to_string(),
            state: Some("open".to_string()),
            owner: Some(SimpleUser {
                login: "acme".to_string(),
                id: 7,
                node_id: None,
                avatar_url: None,
                html_url: None,
                account_type: Some("Organization".to_string()),
                site_admin: None,
            }),
            ..ProjectV2::default()
        };
        let closed = ProjectV2 {
            node_id: Some("PVT_CLOSED".to_string()),
            number: 2,
            state: Some("closed".to_string()),
            title: "Closed project".to_string(),
            owner: open.owner.clone(),
            ..ProjectV2::default()
        };
        let projects = vec![map_project(&open), map_project(&closed)];
        let issues = vec![
            map_issue(&issue_dto(1, 1, "open"), None).unwrap(),
            map_issue(&issue_dto(2, 2, "open"), None).unwrap(),
            map_issue(&issue_dto(3, 3, "open"), None).unwrap(),
        ];
        let items = [
            item(
                31,
                "PVTI_31",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
                "PVT_OPEN",
            ),
            item(
                32,
                "PVTI_32",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 2, "node_id": "I_2", "number": 2, "state": "open"})),
                "PVT_OPEN",
            ),
            item(
                33,
                "PVTI_33",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 3, "node_id": "I_3", "number": 3, "state": "open"})),
                "PVT_CLOSED",
            ),
            item(
                34,
                "PVTI_34",
                Some(ProjectV2ContentType::PullRequest),
                Some(json!({"node_id": "PR_2", "number": 2, "state": "open"})),
                "PVT_OPEN",
            ),
        ];
        let catalog = crate::ProjectFieldCatalog::default();
        let mapped_items = items
            .iter()
            .map(|item| crate::map_project_item(item, &catalog, item_project_id(item), None))
            .collect::<Vec<_>>();
        let grouping = group_issues_by_projects(&projects, &mapped_items, &issues);
        assert_eq!(grouping.projects.len(), 1);
        assert_eq!(grouping.projects[0].project_id, "PVT_OPEN");
        assert_eq!(grouping.projects[0].issue_count, 2);
        assert_eq!(grouping.projects[0].issue_keys, vec!["I_1", "I_2"]);
        assert_eq!(grouping.without_project, vec!["I_3"]);
    }

    fn item_project_id(item: &ProjectV2Item) -> Option<&str> {
        match item.node_id.as_deref() {
            Some("PVTI_33") => Some("PVT_CLOSED"),
            Some("PVTI_34") => Some("PVT_OPEN"),
            _ => Some("PVT_OPEN"),
        }
    }

    #[test]
    fn project_item_fields_drive_due_date_status_and_priority() {
        let fields = vec![
            ProjectV2Field {
                id: 1,
                name: "Priority".to_string(),
                data_type: "single_select".to_string(),
                options: vec![ProjectV2FieldOption {
                    id: "opt_high".to_string(),
                    name: RichText::Plain("High".to_string()),
                    description: None,
                    color: None,
                }],
                ..ProjectV2Field::default()
            },
            ProjectV2Field {
                id: 2,
                name: "Status".to_string(),
                data_type: "single_select".to_string(),
                ..ProjectV2Field::default()
            },
            ProjectV2Field {
                id: 3,
                name: "Date".to_string(),
                data_type: "date".to_string(),
                ..ProjectV2Field::default()
            },
        ];
        let item = ProjectV2Item {
            id: 41,
            node_id: Some("PVTI_41".to_string()),
            content_type: Some(ProjectV2ContentType::Issue),
            content: Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
            fields: vec![
                ProjectV2ItemFieldValue {
                    id: Some(1),
                    name: None,
                    data_type: None,
                    value: Some(json!({"name": {"raw": "High"}})),
                },
                ProjectV2ItemFieldValue {
                    id: Some(2),
                    name: None,
                    data_type: None,
                    value: Some(json!({"name": {"raw": "Done"}})),
                },
                ProjectV2ItemFieldValue {
                    id: Some(3),
                    name: None,
                    data_type: None,
                    value: Some(json!("2027-01-10")),
                },
            ],
            ..ProjectV2Item::default()
        };
        let mapped = map_project_items(Some("PVT_1"), &[item], &fields, Some("octocat"));
        assert_eq!(
            mapped[0].status.as_ref().and_then(|s| s.text.as_deref()),
            Some("Done")
        );
        assert_eq!(mapped[0].due_date.as_deref(), Some("2027-01-10"));
        assert_eq!(mapped[0].priority.level, Some(crate::PriorityLevel::High));

        // Custom project Status "Done" must not drive progress: Issue state is open.
        let issues = vec![map_issue(&issue_dto(1, 1, "open"), None).unwrap()];
        let summary = summarize_project(&mapped, &issues, instant("2027-01-15T12:00:00Z"));
        assert_eq!(summary.issues.progress.as_ref().map(|p| p.closed), Some(0));
        assert_eq!(summary.issues.overdue_issues, Some(1));
    }

    #[test]
    fn mixed_known_and_unknown_issue_states_are_partial_without_progress() {
        let issues = vec![
            map_issue(&issue_dto(1, 1, "open"), Some("octocat")).unwrap(),
            map_issue(&issue_dto(2, 2, "triaged"), Some("octocat")).unwrap(),
        ];
        let metrics = summarize_issue_set(&issues, instant("2027-01-15T12:00:00Z"));
        assert_eq!(metrics.total_issues, 2);
        assert_eq!(metrics.open_issues, None);
        assert_eq!(metrics.closed_issues, None);
        assert_eq!(metrics.progress, None);
        assert_eq!(metrics.issue_data_state, DataState::Partial);

        let items = [
            item(
                51,
                "PVTI_51",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
                "PVT_1",
            ),
            item(
                52,
                "PVTI_52",
                Some(ProjectV2ContentType::Issue),
                Some(json!({"id": 2, "node_id": "I_2", "number": 2, "state": "triaged"})),
                "PVT_1",
            ),
        ];
        let mapped = map_project_items(Some("PVT_1"), &items, &[], Some("octocat"));
        let summary = summarize_project(&mapped, &issues, instant("2027-01-15T12:00:00Z"));
        assert_eq!(summary.issues.total_issues, 2);
        assert_eq!(summary.issues.open_issues, None);
        assert_eq!(summary.issues.closed_issues, None);
        assert_eq!(summary.issues.progress, None);
        assert_eq!(summary.issues.issue_data_state, DataState::Partial);
    }

    #[test]
    fn archived_issue_items_are_excluded_from_active_metrics_and_grouping() {
        let open = ProjectV2 {
            id: 1,
            node_id: Some("PVT_OPEN".to_string()),
            number: 1,
            title: "Open project".to_string(),
            state: Some("open".to_string()),
            owner: Some(SimpleUser {
                login: "acme".to_string(),
                id: 7,
                node_id: None,
                avatar_url: None,
                html_url: None,
                account_type: Some("Organization".to_string()),
                site_admin: None,
            }),
            ..ProjectV2::default()
        };
        let projects = vec![map_project(&open)];
        let issues = vec![
            map_issue(&issue_dto(1, 1, "open"), None).unwrap(),
            map_issue(&issue_dto(2, 2, "closed"), None).unwrap(),
        ];
        let catalog = crate::ProjectFieldCatalog::default();
        let items = [
            ProjectV2Item {
                id: 61,
                node_id: Some("PVTI_61".to_string()),
                content_type: Some(ProjectV2ContentType::Issue),
                content: Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
                ..ProjectV2Item::default()
            },
            ProjectV2Item {
                id: 62,
                node_id: Some("PVTI_62".to_string()),
                content_type: Some(ProjectV2ContentType::Issue),
                archived_at: Some("2027-01-05T00:00:00Z".to_string()),
                content: Some(json!({"id": 2, "node_id": "I_2", "number": 2, "state": "closed"})),
                ..ProjectV2Item::default()
            },
        ];
        let mapped: Vec<ProjectItemView> = items
            .iter()
            .map(|item| crate::map_project_item(item, &catalog, Some("PVT_OPEN"), None))
            .collect();
        let summary = summarize_project(&mapped, &issues, instant("2027-01-15T12:00:00Z"));
        assert_eq!(summary.issues.total_issues, 1);
        assert_eq!(summary.issues.open_issues, Some(1));
        assert_eq!(summary.issues.closed_issues, Some(0));
        assert_eq!(summary.issues.progress.as_ref().map(|p| p.total), Some(1));
        assert_eq!(summary.archived_items, 1);

        let grouping = group_issues_by_projects(&projects, &mapped, &issues);
        assert_eq!(grouping.projects[0].issue_keys, vec!["I_1"]);
        assert_eq!(grouping.projects[0].issue_count, 1);
        assert_eq!(grouping.without_project, vec!["I_2"]);
    }
}

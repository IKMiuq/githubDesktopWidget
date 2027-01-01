use std::fs;
use std::path::PathBuf;
use std::time::SystemTime;

use github_api_client::{
    ContributionsData, GitHubEvent, GitHubUser, Installation, Issue, ProjectV2, ProjectV2Field,
    ProjectV2Item, PullRequest, PullRequestReview, Repository,
};
use github_domain::*;
use serde::de::DeserializeOwned;

fn fixture_path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

fn load_fixture<T: DeserializeOwned>(name: &str) -> T {
    let raw = fs::read_to_string(fixture_path(name)).expect("fixture must be readable");
    serde_json::from_str(&raw).expect("fixture must deserialize to #14 DTO")
}

fn instant(value: &str) -> SystemTime {
    parse_timestamp(Some(value)).expect("valid test timestamp")
}

#[test]
fn profile_fixture_keeps_counts_and_partial_state_honest() {
    let user: GitHubUser = load_fixture("profile.json");
    let profile = map_profile(&user);
    assert_eq!(profile.account_id, 42);
    assert_eq!(profile.login, "octocat");
    assert_eq!(profile.display_name.as_deref(), Some("The Octocat"));
    assert_eq!(profile.public_repos, Some(3));
    assert_eq!(profile.total_private_repos, Some(2));
    assert_eq!(profile.private_repos_state(), DataState::Available);
    assert_eq!(profile.data_state, DataState::Available);
    assert_eq!(profile.account_type.kind, AccountTypeKind::User);

    let missing: GitHubUser = load_fixture("profile_missing.json");
    let profile = map_profile(&missing);
    assert_eq!(profile.public_repos, Some(0));
    assert_eq!(profile.total_private_repos, None);
    assert_eq!(profile.private_repos_state(), DataState::NoData);
    assert_eq!(profile.data_state, DataState::Partial);
    assert_eq!(profile.bio, None);

    let installations: Vec<Installation> = load_fixture("installations.json");
    let overview = map_installations(&installations);
    assert!(!overview.requires_installation);
    assert_eq!(overview.installations.len(), 1);
    assert_eq!(
        overview.installations[0].repository_selection,
        RepositorySelection::Selected
    );
    assert_eq!(
        overview.installations[0]
            .permissions
            .get("metadata")
            .map(String::as_str),
        Some("read")
    );
    assert!(map_installations(&[]).requires_installation);
}

#[test]
fn repository_fixture_sorts_by_activity_with_stable_tiebreaker() {
    let repositories: Vec<Repository> = load_fixture("repositories.json");
    let mut views: Vec<RepositoryView> = repositories.iter().map(map_repository).collect();

    let hello = &views[0];
    assert_eq!(
        hello.last_activity_at.as_deref(),
        Some("2027-01-03T10:00:00Z")
    );
    assert_eq!(hello.workspace, RepositoryWorkspace::Personal);
    assert_eq!(views[1].workspace, RepositoryWorkspace::Organization);
    assert_eq!(views[2].workspace, RepositoryWorkspace::Missing);
    assert_eq!(
        views[2].visibility,
        RepositoryVisibility::Unknown("future_visibility".to_string())
    );
    assert_eq!(views[2].last_activity_at, None);
    assert_eq!(views[3].last_activity_at, None);

    sort_repositories_by_activity(&mut views);
    let names: Vec<&str> = views
        .iter()
        .map(|repository| repository.full_name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["octocat/hello", "acme/platform", "octo/alpha", "octo/zeta"]
    );
}

#[test]
fn project_fixtures_map_state_fields_items_and_unambiguous_progress() {
    let projects: Vec<ProjectV2> = load_fixture("projects.json");
    let project_views: Vec<ProjectView> = projects.iter().map(map_project).collect();
    assert_eq!(project_views[0].state, ProjectState::Open);
    assert!(!project_views[0].hidden_by_default);
    assert_eq!(
        project_views[0].url.as_deref(),
        Some("https://github.com/orgs/acme/projects/2")
    );
    assert!(project_views[1].hidden_by_default);
    assert_eq!(
        project_views[2].state,
        ProjectState::Unknown("future_state".to_string())
    );
    assert!(!project_views[2].hidden_by_default);
    assert_eq!(project_views[2].url, None);
    assert_eq!(project_views[3].state, ProjectState::Missing);
    assert!(!project_views[3].hidden_by_default);

    let fields: Vec<ProjectV2Field> = load_fixture("project_fields.json");
    let items: Vec<ProjectV2Item> = load_fixture("project_items.json");
    let item_views = map_project_items(Some("PVT_OPEN"), &items, &fields, Some("octocat"));
    assert_eq!(item_views[0].content_type, ProjectItemKind::Issue);
    assert_eq!(item_views[0].priority.level, Some(PriorityLevel::High));
    assert_eq!(
        item_views[0]
            .status
            .as_ref()
            .and_then(|status| status.text.as_deref()),
        Some("Done")
    );
    assert_eq!(item_views[0].due_date.as_deref(), Some("2027-01-10"));
    assert_eq!(item_views[3].content_type, ProjectItemKind::PullRequest);
    assert_eq!(
        item_views[3]
            .embedded_pull_request
            .as_ref()
            .map(|pr| pr.lifecycle.clone()),
        Some(PullRequestLifecycle::Open)
    );
    assert_eq!(item_views[3].priority.level, Some(PriorityLevel::Low));
    assert!(item_views[4].is_archived);
    assert_eq!(item_views[4].content_type, ProjectItemKind::DraftIssue);
    assert_eq!(item_views[5].content_type, ProjectItemKind::Unknown);
    assert_eq!(
        item_views[5].content_type_raw.as_deref(),
        Some("FutureThing")
    );
    assert!(!item_views[5].is_archived);

    let issue_items: Vec<Issue> = load_fixture("issues.json");
    let issue_mapping = map_issue_list(&issue_items, Some("octocat"));
    let now = instant("2027-01-15T12:00:00Z");
    let summary = summarize_project(&item_views, &issue_mapping.issues, now);
    assert_eq!(summary.issues.total_issues, 2);
    assert_eq!(summary.issues.open_issues, Some(1));
    assert_eq!(summary.issues.closed_issues, Some(1));
    let progress = summary.issues.progress.expect("unambiguous progress");
    assert_eq!(progress.closed, 1);
    assert_eq!(progress.total, 2);
    assert!((progress.percent - 50.0).abs() < f64::EPSILON);
    assert_eq!(summary.issues.assigned_to_me, Some(1));
    assert_eq!(summary.issues.overdue_issues, Some(1));
    assert_eq!(summary.issues.issue_data_state, DataState::Available);
    assert_eq!(summary.pull_requests, 1);
    assert_eq!(summary.draft_issues, 1);
    assert_eq!(summary.unknown_items, 1);
    assert_eq!(summary.archived_items, 1);

    let grouping = group_issues_by_projects(&project_views, &item_views, &issue_mapping.issues);
    assert_eq!(grouping.projects[0].project_id, "PVT_OPEN");
    assert_eq!(grouping.projects[0].issue_keys, vec!["I_1", "I_2"]);
    assert_eq!(grouping.projects[0].issue_count, 2);
    assert_eq!(grouping.without_project, vec!["I_3"]);
}

#[test]
fn unknown_or_missing_issue_states_never_compute_progress() {
    let items: Vec<ProjectV2Item> = load_fixture("project_items_unknown.json");
    let mapped = map_project_items(Some("PVT_1"), &items, &[], None);
    let summary = summarize_project(&mapped, &[], instant("2027-01-15T12:00:00Z"));
    assert_eq!(summary.issues.total_issues, 2);
    assert_eq!(summary.issues.open_issues, None);
    assert_eq!(summary.issues.closed_issues, None);
    assert_eq!(summary.issues.progress, None);
    assert_eq!(summary.issues.issue_data_state, DataState::NoData);
    assert_eq!(
        mapped[0]
            .embedded_issue
            .as_ref()
            .map(|issue| issue.state.clone()),
        Some(IssueState::Unknown("triaged".to_string()))
    );
    assert_eq!(
        mapped[1]
            .embedded_issue
            .as_ref()
            .map(|issue| issue.state.clone()),
        Some(IssueState::Missing)
    );
}

#[test]
fn issue_fixture_separates_issues_and_pull_requests_and_preserves_unknown_state() {
    let items: Vec<Issue> = load_fixture("issues.json");
    let mapping = map_issue_list(&items, Some("octocat"));
    assert_eq!(mapping.issues.len(), 3);
    assert_eq!(mapping.pull_requests.len(), 1);

    let open = &mapping.issues[0];
    assert_eq!(open.state, IssueState::Open);
    assert_eq!(open.priority.level, Some(PriorityLevel::High));
    assert_eq!(open.due_date.as_deref(), Some("2027-01-10"));
    assert_eq!(open.assigned_to_viewer, Some(true));
    assert_eq!(open.labels, vec!["backend"]);
    assert_eq!(open.comments_count, Some(2));
    assert_eq!(
        open.last_activity_at.as_deref(),
        Some("2027-01-03T10:00:00Z")
    );

    let unknown = &mapping.issues[2];
    assert_eq!(unknown.state, IssueState::Unknown("triaged".to_string()));
    assert!(!unknown.state.is_reliably_closed());
    assert_eq!(
        mapping.pull_requests[0].lifecycle,
        PullRequestLifecycle::Merged
    );
    assert_eq!(
        mapping.pull_requests[0].requested_reviewers_state,
        DataState::NoData
    );
    assert_eq!(
        mapping.pull_requests[0].attention,
        AttentionState::NotRequired
    );

    // The PR-marked `/issues` item must not map as an Issue.
    let pr_item = items.last().expect("PR item fixture");
    assert!(map_issue(pr_item, Some("octocat")).is_none());
    assert!(is_pull_request_item(pr_item));
}

#[test]
fn pull_request_fixture_maps_lifecycle_reviews_and_unresolved_team_requests() {
    let pull_request: PullRequest = load_fixture("pull_request.json");
    let reviews: Vec<PullRequestReview> = load_fixture("reviews.json");
    let mapped = map_pull_request(&pull_request, Some(&reviews), Some("reviewer"));
    assert_eq!(mapped.lifecycle, PullRequestLifecycle::Open);
    assert_eq!(mapped.review.decision, ReviewDecision::Approved);
    assert_eq!(mapped.review.state, DataState::Available);
    assert_eq!(mapped.review.reviews.len(), 2);
    assert_eq!(mapped.viewer_review_requested, Some(true));
    assert_eq!(mapped.attention, AttentionState::Required);
    assert_eq!(mapped.involves_viewer(), Some(true));
    assert_eq!(mapped.authored_by_viewer, Some(false));
    assert_eq!(mapped.head_ref.as_deref(), Some("feature"));
    assert_eq!(mapped.base_ref.as_deref(), Some("main"));
    assert_eq!(
        mapped.last_activity_at.as_deref(),
        Some("2027-01-03T10:00:00Z")
    );

    let without_reviews = map_pull_request(&pull_request, None, Some("octocat"));
    assert_eq!(without_reviews.review.state, DataState::NoData);
    assert_eq!(without_reviews.review.decision, ReviewDecision::NoData);
    assert_eq!(without_reviews.authored_by_viewer, Some(true));
    assert_eq!(without_reviews.attention, AttentionState::NoData);

    let team_pull_request: PullRequest = load_fixture("pull_request_team.json");
    let team = map_pull_request(&team_pull_request, None, Some("reviewer"));
    assert!(team.team_review_requested);
    assert_eq!(team.requested_teams, vec!["core"]);
    assert_eq!(team.viewer_review_requested, None);
    assert_eq!(team.attention, AttentionState::NoData);
    assert_eq!(team.involves_viewer(), None);
}

#[test]
fn events_and_contributions_are_mapped_separately_from_available_data() {
    let events: Vec<GitHubEvent> = load_fixture("events.json");
    let mapped_events = map_events(&events);
    assert_eq!(mapped_events.len(), 3);
    assert_eq!(mapped_events[0].id, "evt-1");
    assert_eq!(mapped_events[0].kind, ActivityEventKind::Push);
    assert_eq!(mapped_events[0].details.commit_count, Some(2));
    assert_eq!(mapped_events[0].html_url, None);

    assert_eq!(mapped_events[1].kind, ActivityEventKind::Issues);
    assert_eq!(
        mapped_events[1].html_url.as_deref(),
        Some("https://github.com/octocat/hello/issues/7")
    );
    assert_eq!(mapped_events[1].details.number, Some(7));

    assert_eq!(mapped_events[2].kind, ActivityEventKind::Unknown);
    assert_eq!(mapped_events[2].event_type, "FutureEvent");
    assert_eq!(mapped_events[2].occurred_at, None);
    assert_eq!(mapped_events[2].html_url, None);

    let complete: ContributionsData = load_fixture("contributions.json");
    let contributions = map_contributions(&complete, false);
    assert_eq!(contributions.state, DataState::Available);
    assert_eq!(contributions.total_contributions, Some(2));
    assert_eq!(contributions.viewer_login.as_deref(), Some("octocat"));
    assert_eq!(contributions.weeks.len(), 1);
    assert_eq!(contributions.weeks[0].days.len(), 2);
    assert_eq!(
        contributions.weeks[0].days[0].level,
        ContributionLevelView::FirstQuartile
    );
    assert_eq!(
        contributions.weeks[0].days[1].level,
        ContributionLevelView::Unknown
    );
    // Contribution totals stay separate from Activity events.
    assert_eq!(mapped_events.len(), 3);

    let restricted: ContributionsData = load_fixture("contributions_restricted.json");
    let restricted_view = map_contributions(&restricted, false);
    assert_eq!(restricted_view.state, DataState::Partial);
    assert_eq!(restricted_view.total_contributions, Some(2));
    assert_eq!(restricted_view.has_any_restricted_contributions, Some(true));
    assert_eq!(
        restricted_view
            .latest_restricted_contribution_date
            .as_deref(),
        Some("2026-12-30")
    );

    let empty: ContributionsData = load_fixture("contributions_empty.json");
    let empty_view = map_contributions(&empty, false);
    assert_eq!(empty_view.state, DataState::NoData);
    assert_eq!(empty_view.total_contributions, None);

    let partial_response = map_contributions(&complete, true);
    assert_eq!(partial_response.state, DataState::Partial);
}

#[test]
fn task_sorting_and_freshness_follow_prd_rules() {
    let issues: Vec<Issue> = load_fixture("issues.json");
    let mapping = map_issue_list(&issues, Some("octocat"));
    let mut high = mapping.issues[0].clone();
    let mut low = mapping.issues[1].clone();
    let mut unknown = mapping.issues[2].clone();

    low.priority = PriorityMapping {
        level: Some(PriorityLevel::Low),
        state: PriorityState::Known,
        raw_values: vec!["Low".to_string()],
    };
    low.last_activity_at = Some("2027-01-02T10:00:00Z".to_string());
    unknown.last_activity_at = Some("2027-01-05T10:00:00Z".to_string());
    unknown.created_at = Some("2027-01-14T10:00:00Z".to_string());
    high.last_activity_at = Some("2027-01-03T10:00:00Z".to_string());

    let mut tied_a = unknown.clone();
    tied_a.node_id = Some("I_A".to_string());
    tied_a.last_activity_at = Some("2027-01-06T10:00:00Z".to_string());
    tied_a.created_at = Some("2027-01-10T10:00:00Z".to_string());
    let mut tied_b = tied_a.clone();
    tied_b.node_id = Some("I_B".to_string());
    tied_b.created_at = Some("2027-01-11T10:00:00Z".to_string());

    let mut tasks = vec![unknown, low, high, tied_a, tied_b];
    sort_issues(&mut tasks);
    let node_ids: Vec<&str> = tasks
        .iter()
        .map(|issue| issue.node_id.as_deref().unwrap_or(""))
        .collect();
    // High -> Low -> unknown (tie: newer created_at first, then older node id).
    assert_eq!(node_ids, vec!["I_1", "I_2", "I_B", "I_A", "I_3"]);

    let now = instant("2027-01-15T12:00:00Z");
    let mut boundary = mapping.issues[0].clone();
    boundary.created_at = Some("2027-01-14T12:00:01Z".to_string());
    let freshness = boundary.freshness(now);
    assert_eq!(freshness.is_new, Some(true));

    boundary.created_at = Some("2027-01-14T12:00:00Z".to_string());
    assert_eq!(boundary.freshness(now).is_new, Some(false));

    boundary.last_activity_at = Some("2027-01-12T12:00:00Z".to_string());
    assert_eq!(boundary.freshness(now).is_inactive, Some(false));
    boundary.last_activity_at = Some("2027-01-12T11:59:59Z".to_string());
    assert_eq!(boundary.freshness(now).is_inactive, Some(true));

    boundary.last_activity_at = None;
    assert_eq!(boundary.freshness(now).is_inactive, None);
}

#[test]
fn mapped_views_serialize_camel_case_and_preserve_unknown_raw_values() {
    let projects: Vec<ProjectV2> = load_fixture("projects.json");
    let unknown = map_project(&projects[2]);
    let json = serde_json::to_value(&unknown).expect("serializable project view");
    assert_eq!(json["state"]["kind"], "unknown");
    assert_eq!(json["state"]["raw"], "future_state");
    assert_eq!(json["hiddenByDefault"], false);
    assert_eq!(json["ownerType"]["kind"], "missing");

    let profile: GitHubUser = load_fixture("profile.json");
    let profile_json = serde_json::to_value(map_profile(&profile)).expect("serializable profile");
    assert_eq!(profile_json["accountId"], 42);
    assert_eq!(profile_json["totalPrivateRepos"], 2);
    assert_eq!(profile_json["dataState"], "available");
}

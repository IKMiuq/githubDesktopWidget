use github_api_client::{Issue, PullRequest, PullRequestReview, Team};
use serde::{Deserialize, Serialize};

use crate::common::{
    contains_login, evaluate_freshness, max_timestamp, non_empty, valid_timestamp, DataState,
    Freshness,
};
use crate::priority::{priority_from_issue_fields, PriorityMapping};
use crate::TaskSortKey;

/// Pull request lifecycle (`state`/`draft`/`merged`/`merged_at`).
///
/// Unknown states are preserved and are never treated as merged/closed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "raw", rename_all = "snake_case")]
pub enum PullRequestLifecycle {
    /// Open draft PR.
    Draft,
    /// Open non-draft PR.
    Open,
    /// Merged PR (confirmed by `merged` or `merged_at`).
    Merged,
    /// Closed without a confirmed merge.
    Closed,
    /// Unknown future state string, preserved verbatim.
    Unknown(String),
    /// State/evidence unavailable; not treated as completed.
    Missing,
}

impl PullRequestLifecycle {
    fn from_parts(
        state: Option<&str>,
        draft: Option<bool>,
        merged: bool,
        merged_at: Option<&str>,
    ) -> Self {
        if merged || merged_at.is_some() {
            return Self::Merged;
        }
        match non_empty(state) {
            Some(value) if value.eq_ignore_ascii_case("closed") => Self::Closed,
            Some(value) if value.eq_ignore_ascii_case("open") => match draft {
                Some(true) => Self::Draft,
                Some(false) => Self::Open,
                // Draft flag is required to distinguish an open PR from a draft.
                None => Self::Missing,
            },
            Some(value) => Self::Unknown(value),
            None if draft == Some(true) => Self::Draft,
            None => Self::Missing,
        }
    }

    /// True when the lifecycle is reliably merged.
    pub fn is_merged(&self) -> bool {
        matches!(self, Self::Merged)
    }
}

/// Individual PR review state with unknown preservation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "raw", rename_all = "snake_case")]
pub enum ReviewState {
    /// `APPROVED`.
    Approved,
    /// `CHANGES_REQUESTED`.
    ChangesRequested,
    /// `COMMENTED`.
    Commented,
    /// `DISMISSED`.
    Dismissed,
    /// `PENDING`.
    Pending,
    /// Unknown future review state, preserved verbatim.
    Unknown(String),
    /// State missing/empty.
    Missing,
}

impl ReviewState {
    fn from_raw(raw: Option<&str>) -> Self {
        match non_empty(raw) {
            Some(value) if value.eq_ignore_ascii_case("approved") => Self::Approved,
            Some(value) if value.eq_ignore_ascii_case("changes_requested") => {
                Self::ChangesRequested
            }
            Some(value) if value.eq_ignore_ascii_case("commented") => Self::Commented,
            Some(value) if value.eq_ignore_ascii_case("dismissed") => Self::Dismissed,
            Some(value) if value.eq_ignore_ascii_case("pending") => Self::Pending,
            Some(value) => Self::Unknown(value),
            None => Self::Missing,
        }
    }
}

/// Mapped review entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewView {
    /// Review id.
    pub id: u64,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// Reviewer login.
    pub reviewer_login: Option<String>,
    /// Review state with unknown preservation.
    pub state: ReviewState,
    /// Submission timestamp (raw RFC 3339).
    pub submitted_at: Option<String>,
}

/// Aggregated review decision from submitted reviews.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewDecision {
    /// At least one latest review approves and none requests changes.
    Approved,
    /// At least one latest review requests changes.
    ChangesRequested,
    /// Reviews are present but none approves/requests changes.
    NoDecision,
    /// Unknown review state or ambiguous ordering; not treated as success.
    Unknown,
    /// Review data was not fetched.
    NoData,
}

/// Review summary kept separate from the PR lifecycle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewSummary {
    /// Aggregated decision.
    pub decision: ReviewDecision,
    /// Data availability for reviews.
    pub state: DataState,
    /// Mapped reviews.
    pub reviews: Vec<ReviewView>,
}

impl ReviewSummary {
    /// Summary when reviews were not fetched.
    pub fn no_data() -> Self {
        Self {
            decision: ReviewDecision::NoData,
            state: DataState::NoData,
            reviews: Vec::new(),
        }
    }
}

/// Attention indicator derived only from confirmed review data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AttentionState {
    /// Confirmed direct review request or changes requested on the viewer's PR.
    Required,
    /// Confirmed absence of the attention conditions.
    NotRequired,
    /// Review/team data is unavailable or unresolved.
    NoData,
}

/// Mapped Pull Request with lifecycle, review state and attention separated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestView {
    /// Numeric PR id.
    pub id: u64,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// PR number.
    pub number: u64,
    /// Title.
    pub title: String,
    /// Body.
    pub body: Option<String>,
    /// Author login.
    pub author_login: Option<String>,
    /// Assignee logins.
    pub assignees: Vec<String>,
    /// Lifecycle state.
    pub lifecycle: PullRequestLifecycle,
    /// Draft flag from the API; `None` when the source did not provide it.
    pub draft: Option<bool>,
    /// Merged flag from the API.
    pub merged: bool,
    /// Merged timestamp (raw).
    pub merged_at: Option<String>,
    /// Closed timestamp (raw).
    pub closed_at: Option<String>,
    /// Creation timestamp (raw).
    pub created_at: Option<String>,
    /// Update timestamp (raw).
    pub updated_at: Option<String>,
    /// Reliable last activity (`updated_at`/`closed_at`/`merged_at`).
    pub last_activity_at: Option<String>,
    /// HTML URL only as provided by the API.
    pub html_url: Option<String>,
    /// Head branch name.
    pub head_ref: Option<String>,
    /// Base branch name.
    pub base_ref: Option<String>,
    /// Label names.
    pub labels: Vec<String>,
    /// Comment counter.
    pub comments_count: Option<u64>,
    /// Review comment counter.
    pub review_comments_count: Option<u64>,
    /// Directly requested reviewer logins.
    pub requested_reviewers: Vec<String>,
    /// Requested teams (cannot be resolved to users without `Members`).
    pub requested_teams: Vec<String>,
    /// True when unresolved team review requests are present.
    pub team_review_requested: bool,
    /// Availability of the requested-reviewers data.
    pub requested_reviewers_state: DataState,
    /// Direct viewer review request; `None` when unknown/team-only.
    pub viewer_review_requested: Option<bool>,
    /// Viewer authored this PR (`None` when viewer/author is unknown).
    pub authored_by_viewer: Option<bool>,
    /// Viewer is assigned (`None` when viewer is unknown).
    pub assigned_to_viewer: Option<bool>,
    /// Review summary kept separate from lifecycle.
    pub review: ReviewSummary,
    /// Confirmed attention state.
    pub attention: AttentionState,
    /// Priority mapped from available fields (PR DTO has none by default).
    pub priority: PriorityMapping,
}

impl PullRequestView {
    /// Stable identity preferring the GitHub node id.
    pub fn dedup_key(&self) -> String {
        crate::common::stable_identity(
            self.node_id.as_deref(),
            self.id,
            None,
            self.number,
            &self.title,
        )
    }

    /// Freshness thresholds evaluated at `now`.
    pub fn freshness(&self, now: std::time::SystemTime) -> Freshness {
        evaluate_freshness(
            self.created_at.as_deref(),
            self.last_activity_at.as_deref(),
            now,
        )
    }

    /// Default task sort key using this PR's mapped priority.
    pub fn sort_key(&self) -> TaskSortKey<'_> {
        TaskSortKey {
            priority: &self.priority,
            last_activity_at: self.last_activity_at.as_deref(),
            created_at: self.created_at.as_deref(),
            node_id: self.node_id.as_deref(),
        }
    }

    /// Whether the viewer participates in the PR (author/assignee/reviewer).
    ///
    /// Returns `None` when available data cannot decide (for example unknown
    /// viewer, missing requested-reviewers data or unresolved team request).
    pub fn involves_viewer(&self) -> Option<bool> {
        if self.authored_by_viewer == Some(true)
            || self.assigned_to_viewer == Some(true)
            || self.viewer_review_requested == Some(true)
        {
            return Some(true);
        }
        if self.authored_by_viewer.is_none()
            || self.assigned_to_viewer.is_none()
            || self.requested_reviewers_state != DataState::Available
            || self.viewer_review_requested.is_none()
        {
            return None;
        }
        Some(false)
    }
}

/// Map a full Pull Request DTO.
///
/// `reviews` is optional: passing `None` keeps review state as `NoData`
/// instead of claiming "no reviews".
pub fn map_pull_request(
    pull_request: &PullRequest,
    reviews: Option<&[PullRequestReview]>,
    viewer_login: Option<&str>,
) -> PullRequestView {
    map_pull_request_inner(pull_request, reviews, viewer_login, true)
}

/// Map a Pull Request embedded in a Project item, where requested-reviewer
/// data is not present and is therefore represented as `NoData`.
pub(crate) fn map_embedded_pull_request(
    pull_request: &PullRequest,
    viewer_login: Option<&str>,
) -> PullRequestView {
    map_pull_request_inner(pull_request, None, viewer_login, false)
}

fn map_pull_request_inner(
    pull_request: &PullRequest,
    reviews: Option<&[PullRequestReview]>,
    viewer_login: Option<&str>,
    reviewer_data_available: bool,
) -> PullRequestView {
    let state_raw = non_empty(Some(pull_request.state.as_str()));
    let merged_at = valid_timestamp(pull_request.merged_at.as_deref());
    let closed_at = non_empty(pull_request.closed_at.as_deref());
    let lifecycle = PullRequestLifecycle::from_parts(
        state_raw.as_deref(),
        Some(pull_request.draft),
        pull_request.merged,
        merged_at.as_deref(),
    );
    let author_login = pull_request
        .user
        .as_ref()
        .and_then(|user| non_empty(Some(user.login.as_str())));
    let assignees = login_list(&pull_request.assignees);
    let (
        requested_reviewers,
        requested_teams,
        team_review_requested,
        requested_reviewers_state,
        viewer_review_requested,
    ) = if reviewer_data_available {
        let requested_reviewers = login_list(&pull_request.requested_reviewers);
        let requested_teams: Vec<String> = pull_request
            .requested_teams
            .iter()
            .filter_map(team_identifier)
            .collect();
        // Any entry in `requested_teams` is an unresolved team review request,
        // even when the payload omits slug/name.
        let team_review_requested = !pull_request.requested_teams.is_empty();
        let viewer_review_requested = match contains_login(&requested_reviewers, viewer_login) {
            Some(true) => Some(true),
            Some(false) if team_review_requested => None,
            Some(false) => Some(false),
            None => None,
        };
        (
            requested_reviewers,
            requested_teams,
            team_review_requested,
            DataState::Available,
            viewer_review_requested,
        )
    } else {
        (Vec::new(), Vec::new(), false, DataState::NoData, None)
    };
    let authored_by_viewer = login_equals(author_login.as_deref(), viewer_login);
    let assigned_to_viewer = contains_login(&assignees, viewer_login);
    let review = map_review_summary(reviews);
    let attention = compute_attention(
        &lifecycle,
        viewer_login,
        authored_by_viewer,
        viewer_review_requested,
        requested_reviewers_state,
        &review,
    );

    let updated_at = non_empty(pull_request.updated_at.as_deref());
    let created_at = non_empty(pull_request.created_at.as_deref());
    let last_activity_at = max_timestamp(&[
        updated_at.as_deref(),
        closed_at.as_deref(),
        merged_at.as_deref(),
    ]);

    PullRequestView {
        id: pull_request.id,
        node_id: non_empty(pull_request.node_id.as_deref()),
        number: pull_request.number,
        title: pull_request.title.trim().to_string(),
        body: non_empty(pull_request.body.as_deref()),
        author_login,
        assignees,
        lifecycle,
        draft: Some(pull_request.draft),
        merged: pull_request.merged,
        merged_at,
        closed_at,
        created_at,
        updated_at,
        last_activity_at,
        html_url: non_empty(pull_request.html_url.as_deref()),
        head_ref: pull_request
            .head
            .as_ref()
            .and_then(|head| non_empty(head.ref_name.as_deref())),
        base_ref: pull_request
            .base
            .as_ref()
            .and_then(|base| non_empty(base.ref_name.as_deref())),
        labels: label_names(&pull_request.labels),
        comments_count: pull_request.comments,
        review_comments_count: pull_request.review_comments,
        requested_reviewers,
        requested_teams,
        team_review_requested,
        requested_reviewers_state,
        viewer_review_requested,
        authored_by_viewer,
        assigned_to_viewer,
        review,
        attention,
        priority: PriorityMapping::missing(),
    }
}

/// Map a Pull Request that arrived as an `/issues` item with the
/// `pull_request` marker.
///
/// Returns `None` when the marker is absent (so callers keep Issues and PRs
/// strictly separate). Review/requested-reviewer data is not available from
/// the issues endpoint and is represented as `NoData`.
pub fn map_pull_request_from_issue_item(
    issue: &Issue,
    viewer_login: Option<&str>,
) -> Option<PullRequestView> {
    let marker = issue.pull_request.as_ref()?;
    let state_raw = non_empty(Some(issue.state.as_str()));
    let merged_at = valid_timestamp(marker.merged_at.as_deref());
    let merged = merged_at.is_some();
    let draft = issue.draft;
    let lifecycle =
        PullRequestLifecycle::from_parts(state_raw.as_deref(), draft, merged, merged_at.as_deref());
    let author_login = issue
        .user
        .as_ref()
        .and_then(|user| non_empty(Some(user.login.as_str())));
    let assignees = login_list(&issue.assignees);
    let authored_by_viewer = login_equals(author_login.as_deref(), viewer_login);
    let assigned_to_viewer = contains_login(&assignees, viewer_login);
    let review = ReviewSummary::no_data();
    let attention = compute_attention(
        &lifecycle,
        viewer_login,
        authored_by_viewer,
        None,
        DataState::NoData,
        &review,
    );
    let updated_at = non_empty(issue.updated_at.as_deref());
    let closed_at = non_empty(issue.closed_at.as_deref());
    let created_at = non_empty(issue.created_at.as_deref());
    let last_activity_at = max_timestamp(&[
        updated_at.as_deref(),
        closed_at.as_deref(),
        merged_at.as_deref(),
    ]);

    Some(PullRequestView {
        id: issue.id,
        node_id: non_empty(issue.node_id.as_deref()),
        number: issue.number,
        title: issue.title.trim().to_string(),
        body: non_empty(issue.body.as_deref()),
        author_login,
        assignees,
        lifecycle,
        draft,
        merged,
        merged_at,
        closed_at,
        created_at,
        updated_at,
        last_activity_at,
        html_url: non_empty(issue.html_url.as_deref()),
        head_ref: None,
        base_ref: None,
        labels: label_names(&issue.labels),
        comments_count: issue.comments,
        review_comments_count: None,
        requested_reviewers: Vec::new(),
        requested_teams: Vec::new(),
        team_review_requested: false,
        requested_reviewers_state: DataState::NoData,
        viewer_review_requested: None,
        authored_by_viewer,
        assigned_to_viewer,
        review,
        attention,
        priority: priority_from_issue_fields(&issue.issue_field_values),
    })
}

fn map_review_summary(reviews: Option<&[PullRequestReview]>) -> ReviewSummary {
    let Some(reviews) = reviews else {
        return ReviewSummary::no_data();
    };
    let mapped: Vec<ReviewView> = reviews
        .iter()
        .map(|review| ReviewView {
            id: review.id,
            node_id: non_empty(review.node_id.as_deref()),
            reviewer_login: review
                .user
                .as_ref()
                .and_then(|user| non_empty(Some(user.login.as_str()))),
            state: ReviewState::from_raw(review.state.as_deref()),
            submitted_at: non_empty(review.submitted_at.as_deref()),
        })
        .collect();

    if mapped.is_empty() {
        return ReviewSummary {
            decision: ReviewDecision::NoDecision,
            state: DataState::Available,
            reviews: mapped,
        };
    }
    if mapped
        .iter()
        .any(|review| matches!(review.state, ReviewState::Unknown(_) | ReviewState::Missing))
    {
        return ReviewSummary {
            decision: ReviewDecision::Unknown,
            state: DataState::Partial,
            reviews: mapped,
        };
    }

    // Pending reviews are unsubmitted and do not form a decision.
    let submitted: Vec<(usize, &ReviewView)> = mapped
        .iter()
        .enumerate()
        .filter(|(_, review)| review.state != ReviewState::Pending)
        .collect();
    if submitted.is_empty() {
        return ReviewSummary {
            decision: ReviewDecision::NoDecision,
            state: DataState::Available,
            reviews: mapped,
        };
    }

    let mut groups: std::collections::BTreeMap<String, Vec<(usize, &ReviewView)>> =
        std::collections::BTreeMap::new();
    for (index, review) in submitted {
        let key = review
            .reviewer_login
            .clone()
            .unwrap_or_else(|| format!("review:{}", review.id));
        groups.entry(key).or_default().push((index, review));
    }

    let mut latest_states: Vec<ReviewState> = Vec::new();
    for group in groups.values() {
        if group.len() == 1 {
            latest_states.push(group[0].1.state.clone());
            continue;
        }
        let mut parsed: Vec<(std::time::SystemTime, usize, &ReviewState)> = Vec::new();
        for (index, review) in group {
            let Some(timestamp) = crate::parse_timestamp(review.submitted_at.as_deref()) else {
                return ReviewSummary {
                    decision: ReviewDecision::Unknown,
                    state: DataState::Partial,
                    reviews: mapped,
                };
            };
            parsed.push((timestamp, *index, &review.state));
        }
        parsed.sort_by_key(|(timestamp, index, _)| (*timestamp, *index));
        let Some(max_timestamp) = parsed.last().map(|(timestamp, _, _)| *timestamp) else {
            continue;
        };
        let tied: Vec<&ReviewState> = parsed
            .iter()
            .filter(|(timestamp, _, _)| *timestamp == max_timestamp)
            .map(|(_, _, state)| *state)
            .collect();
        let first = tied[0];
        if tied.iter().any(|state| *state != first) {
            return ReviewSummary {
                decision: ReviewDecision::Unknown,
                state: DataState::Partial,
                reviews: mapped,
            };
        }
        if let Some(state) = tied.first() {
            latest_states.push((*state).clone());
        }
    }

    let decision = if latest_states.contains(&ReviewState::ChangesRequested) {
        ReviewDecision::ChangesRequested
    } else if latest_states.contains(&ReviewState::Approved) {
        ReviewDecision::Approved
    } else {
        ReviewDecision::NoDecision
    };

    ReviewSummary {
        decision,
        state: DataState::Available,
        reviews: mapped,
    }
}

fn compute_attention(
    lifecycle: &PullRequestLifecycle,
    viewer_login: Option<&str>,
    authored_by_viewer: Option<bool>,
    viewer_review_requested: Option<bool>,
    requested_reviewers_state: DataState,
    review: &ReviewSummary,
) -> AttentionState {
    if matches!(
        lifecycle,
        PullRequestLifecycle::Merged | PullRequestLifecycle::Closed
    ) {
        return AttentionState::NotRequired;
    }
    let viewer_known = viewer_login
        .map(str::trim)
        .is_some_and(|login| !login.is_empty());
    if !viewer_known {
        return AttentionState::NoData;
    }
    if viewer_review_requested == Some(true) {
        return AttentionState::Required;
    }
    if authored_by_viewer == Some(true) && review.decision == ReviewDecision::ChangesRequested {
        return AttentionState::Required;
    }
    if requested_reviewers_state != DataState::Available || viewer_review_requested.is_none() {
        return AttentionState::NoData;
    }
    if authored_by_viewer.is_none() {
        return AttentionState::NoData;
    }
    if authored_by_viewer == Some(true)
        && matches!(
            review.decision,
            ReviewDecision::NoData | ReviewDecision::Unknown
        )
    {
        return AttentionState::NoData;
    }
    AttentionState::NotRequired
}

fn login_list(users: &[github_api_client::SimpleUser]) -> Vec<String> {
    users
        .iter()
        .filter_map(|user| non_empty(Some(user.login.as_str())))
        .collect()
}

fn label_names(labels: &[github_api_client::Label]) -> Vec<String> {
    labels
        .iter()
        .filter_map(|label| non_empty(Some(label.name.as_str())))
        .collect()
}

fn login_equals(login: Option<&str>, viewer_login: Option<&str>) -> Option<bool> {
    let viewer = viewer_login?.trim();
    if viewer.is_empty() {
        return None;
    }
    let login = login?.trim();
    if login.is_empty() {
        return None;
    }
    Some(login.eq_ignore_ascii_case(viewer))
}

fn team_identifier(team: &Team) -> Option<String> {
    non_empty(team.slug.as_deref())
        .or_else(|| non_empty(team.name.as_deref()))
        .or_else(|| non_empty(team.node_id.as_deref()))
        .or_else(|| team.id.map(|id| format!("id:{id}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_api_client::{PullRequestRef, SimpleUser, Team};

    fn user(login: &str) -> SimpleUser {
        SimpleUser {
            login: login.to_string(),
            id: 1,
            node_id: None,
            avatar_url: None,
            html_url: None,
            account_type: Some("User".to_string()),
            site_admin: None,
        }
    }

    fn base_pr() -> PullRequest {
        PullRequest {
            id: 8001,
            node_id: Some("PR_1".to_string()),
            number: 11,
            title: "Synthetic PR".to_string(),
            state: "open".to_string(),
            draft: false,
            merged: false,
            created_at: Some("2027-01-01T10:00:00Z".to_string()),
            updated_at: Some("2027-01-03T10:00:00Z".to_string()),
            user: Some(user("octocat")),
            html_url: Some("https://github.com/octo/hello/pull/11".to_string()),
            head: Some(PullRequestRef {
                ref_name: Some("feature".to_string()),
                ..PullRequestRef::default()
            }),
            base: Some(PullRequestRef {
                ref_name: Some("main".to_string()),
                ..PullRequestRef::default()
            }),
            ..PullRequest::default()
        }
    }

    #[test]
    fn lifecycle_separates_draft_open_merged_closed_and_unknown() {
        let open = map_pull_request(&base_pr(), None, Some("octocat"));
        assert_eq!(open.lifecycle, PullRequestLifecycle::Open);

        let mut draft = base_pr();
        draft.draft = true;
        assert_eq!(
            map_pull_request(&draft, None, None).lifecycle,
            PullRequestLifecycle::Draft
        );

        let mut merged = base_pr();
        merged.state = "closed".to_string();
        merged.merged = true;
        merged.merged_at = Some("2027-01-04T10:00:00Z".to_string());
        assert_eq!(
            map_pull_request(&merged, None, None).lifecycle,
            PullRequestLifecycle::Merged
        );

        let mut closed = base_pr();
        closed.state = "closed".to_string();
        closed.closed_at = Some("2027-01-04T10:00:00Z".to_string());
        assert_eq!(
            map_pull_request(&closed, None, None).lifecycle,
            PullRequestLifecycle::Closed
        );

        let mut unknown = base_pr();
        unknown.state = "queued_for_merge".to_string();
        let mapped = map_pull_request(&unknown, None, None);
        assert_eq!(
            mapped.lifecycle,
            PullRequestLifecycle::Unknown("queued_for_merge".to_string())
        );
        assert!(!mapped.lifecycle.is_merged());

        let mut missing = base_pr();
        missing.state.clear();
        assert_eq!(
            map_pull_request(&missing, None, None).lifecycle,
            PullRequestLifecycle::Missing
        );
    }

    #[test]
    fn team_review_requests_are_not_resolved_to_the_viewer() {
        let mut pr = base_pr();
        pr.requested_teams = vec![Team {
            id: None,
            node_id: None,
            name: Some("Core".to_string()),
            slug: Some("core".to_string()),
            description: None,
            privacy: None,
            html_url: None,
        }];
        let mapped = map_pull_request(&pr, None, Some("reviewer"));
        assert!(mapped.team_review_requested);
        assert_eq!(mapped.viewer_review_requested, None);
        assert_eq!(mapped.attention, AttentionState::NoData);
        assert_eq!(mapped.involves_viewer(), None);

        pr.requested_reviewers = vec![user("reviewer")];
        let mapped = map_pull_request(&pr, None, Some("reviewer"));
        assert_eq!(mapped.viewer_review_requested, Some(true));
        assert_eq!(mapped.attention, AttentionState::Required);
    }

    #[test]
    fn team_review_request_without_slug_or_name_stays_unresolved() {
        let mut pr = base_pr();
        pr.requested_teams = vec![Team {
            id: None,
            node_id: None,
            name: None,
            slug: None,
            description: None,
            privacy: None,
            html_url: None,
        }];
        let mapped = map_pull_request(&pr, None, Some("reviewer"));
        assert!(mapped.team_review_requested);
        assert!(mapped.requested_teams.is_empty());
        assert_eq!(mapped.viewer_review_requested, None);
        assert_eq!(mapped.attention, AttentionState::NoData);
        assert_eq!(mapped.involves_viewer(), None);

        pr.requested_teams[0].id = Some(5);
        pr.requested_teams[0].node_id = Some("T_5".to_string());
        let mapped = map_pull_request(&pr, None, Some("reviewer"));
        assert!(mapped.team_review_requested);
        assert_eq!(mapped.requested_teams, vec!["T_5"]);
        assert_eq!(mapped.attention, AttentionState::NoData);
    }

    #[test]
    fn missing_author_keeps_viewer_authorship_and_attention_unknown() {
        let mut pr = base_pr();
        pr.user = None;
        let mapped = map_pull_request(&pr, None, Some("octocat"));
        assert_eq!(mapped.author_login, None);
        assert_eq!(mapped.authored_by_viewer, None);
        assert_eq!(mapped.attention, AttentionState::NoData);
        assert_eq!(mapped.involves_viewer(), None);

        let mut issue = Issue {
            id: 1003,
            node_id: Some("PR_MISSING_AUTHOR".to_string()),
            number: 14,
            title: "PR without author".to_string(),
            state: "open".to_string(),
            draft: Some(false),
            pull_request: Some(github_api_client::IssuePullRequestLink::default()),
            ..Issue::default()
        };
        let mapped = map_pull_request_from_issue_item(&issue, Some("octocat")).unwrap();
        assert_eq!(mapped.author_login, None);
        assert_eq!(mapped.authored_by_viewer, None);
        assert_eq!(mapped.attention, AttentionState::NoData);
        assert_eq!(mapped.involves_viewer(), None);

        issue.user = Some(user("octocat"));
        let mapped = map_pull_request_from_issue_item(&issue, Some("octocat")).unwrap();
        assert_eq!(mapped.authored_by_viewer, Some(true));
    }

    #[test]
    fn invalid_merged_at_does_not_imply_merged_and_confirmed_signals_win() {
        let mut pr = base_pr();
        pr.state = "closed".to_string();
        pr.merged_at = Some("not-a-timestamp".to_string());
        let mapped = map_pull_request(&pr, None, None);
        assert_eq!(mapped.merged_at, None);
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Closed);

        pr.merged = true;
        let mapped = map_pull_request(&pr, None, None);
        assert_eq!(mapped.merged_at, None);
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Merged);

        pr.merged = false;
        pr.merged_at = Some("2027-01-04T10:00:00Z".to_string());
        let mapped = map_pull_request(&pr, None, None);
        assert_eq!(mapped.merged_at.as_deref(), Some("2027-01-04T10:00:00Z"));
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Merged);

        let mut issue = Issue {
            id: 1004,
            node_id: Some("PR_INVALID_MERGED_AT".to_string()),
            number: 15,
            title: "PR with invalid merged_at".to_string(),
            state: "closed".to_string(),
            pull_request: Some(github_api_client::IssuePullRequestLink {
                merged_at: Some("2027-01-04T10:00:00Zgarbage".to_string()),
                ..github_api_client::IssuePullRequestLink::default()
            }),
            ..Issue::default()
        };
        let mapped = map_pull_request_from_issue_item(&issue, None).unwrap();
        assert!(!mapped.merged);
        assert_eq!(mapped.merged_at, None);
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Closed);

        issue.pull_request = Some(github_api_client::IssuePullRequestLink {
            merged_at: Some("2027-01-04T10:00:00Z".to_string()),
            ..github_api_client::IssuePullRequestLink::default()
        });
        let mapped = map_pull_request_from_issue_item(&issue, None).unwrap();
        assert!(mapped.merged);
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Merged);
    }

    #[test]
    fn embedded_pr_without_reviewer_data_does_not_imply_available_attention() {
        let mapped = map_embedded_pull_request(&base_pr(), Some("reviewer"));
        assert_eq!(mapped.requested_reviewers_state, DataState::NoData);
        assert_eq!(mapped.viewer_review_requested, None);
        assert!(!mapped.team_review_requested);
        assert_eq!(mapped.attention, AttentionState::NoData);
        assert_eq!(mapped.involves_viewer(), None);
    }

    #[test]
    fn unknown_review_state_is_not_treated_as_approved() {
        let reviews = vec![PullRequestReview {
            id: 1,
            user: Some(user("reviewer")),
            state: Some("FUTURE_APPROVAL".to_string()),
            submitted_at: Some("2027-01-03T10:00:00Z".to_string()),
            ..PullRequestReview::default()
        }];
        let mapped = map_pull_request(&base_pr(), Some(&reviews), Some("reviewer"));
        assert_eq!(mapped.review.decision, ReviewDecision::Unknown);
        assert_eq!(mapped.review.state, DataState::Partial);

        let approved = vec![PullRequestReview {
            id: 2,
            user: Some(user("reviewer")),
            state: Some("APPROVED".to_string()),
            submitted_at: Some("2027-01-03T10:00:00Z".to_string()),
            ..PullRequestReview::default()
        }];
        let mapped = map_pull_request(&base_pr(), Some(&approved), Some("reviewer"));
        assert_eq!(mapped.review.decision, ReviewDecision::Approved);
        assert_eq!(mapped.attention, AttentionState::NotRequired);
    }

    #[test]
    fn changes_requested_requires_attention_only_for_authored_pr() {
        let reviews = vec![PullRequestReview {
            id: 3,
            user: Some(user("reviewer")),
            state: Some("CHANGES_REQUESTED".to_string()),
            submitted_at: Some("2027-01-03T10:00:00Z".to_string()),
            ..PullRequestReview::default()
        }];
        let authored = map_pull_request(&base_pr(), Some(&reviews), Some("octocat"));
        assert_eq!(authored.review.decision, ReviewDecision::ChangesRequested);
        assert_eq!(authored.attention, AttentionState::Required);

        let other = map_pull_request(&base_pr(), Some(&reviews), Some("someone"));
        assert_eq!(other.attention, AttentionState::NotRequired);
    }

    #[test]
    fn issue_list_pr_items_do_not_mix_with_issues() {
        let mut issue = Issue {
            id: 1002,
            node_id: Some("PR_AS_ISSUE".to_string()),
            number: 13,
            title: "PR from issues".to_string(),
            state: "open".to_string(),
            draft: Some(false),
            pull_request: Some(github_api_client::IssuePullRequestLink {
                url: Some("https://api.github.com/repos/octo/hello/pulls/13".to_string()),
                html_url: Some("https://github.com/octo/hello/pull/13".to_string()),
                merged_at: None,
            }),
            ..Issue::default()
        };
        let mapped = map_pull_request_from_issue_item(&issue, Some("octocat")).unwrap();
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Open);
        assert_eq!(mapped.draft, Some(false));
        assert_eq!(mapped.requested_reviewers_state, DataState::NoData);
        assert_eq!(mapped.attention, AttentionState::NoData);

        issue.draft = Some(true);
        let mapped = map_pull_request_from_issue_item(&issue, Some("octocat")).unwrap();
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Draft);
        assert_eq!(mapped.draft, Some(true));

        issue.draft = None;
        let mapped = map_pull_request_from_issue_item(&issue, Some("octocat")).unwrap();
        assert_eq!(mapped.lifecycle, PullRequestLifecycle::Missing);
        assert_eq!(mapped.draft, None);
    }
}

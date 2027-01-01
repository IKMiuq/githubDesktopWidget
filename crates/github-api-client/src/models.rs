//! Typed DTOs for the read-only GitHub REST/GraphQL endpoints used by the MVP.
//!
//! Field names mirror the GitHub API (`snake_case` for REST, camelCase for
//! GraphQL via `serde(rename)`). Unknown extra fields are ignored by serde;
//! open-ended enums (state, event type, review state, ...) are kept as strings
//! so domain mapping in Vikunja #17/#19/#22 can render unknown values
//! neutrally instead of failing the whole response.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::pagination::PagePayload;
use crate::rate_limit::GraphQlRateLimit;

// ---------------------------------------------------------------------------
// Users (A7/A8)
// ---------------------------------------------------------------------------

/// Public/authenticated user profile (`GET /user`, `GET /users/{username}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GitHubUser {
    /// Login name.
    pub login: String,
    /// Numeric stable GitHub user id.
    pub id: u64,
    /// GraphQL node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Avatar URL.
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// Profile HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Display name.
    #[serde(default)]
    pub name: Option<String>,
    /// Company.
    #[serde(default)]
    pub company: Option<String>,
    /// Blog URL.
    #[serde(default)]
    pub blog: Option<String>,
    /// Location.
    #[serde(default)]
    pub location: Option<String>,
    /// Public email (may be absent).
    #[serde(default)]
    pub email: Option<String>,
    /// Bio.
    #[serde(default)]
    pub bio: Option<String>,
    /// Twitter username.
    #[serde(default)]
    pub twitter_username: Option<String>,
    /// Public repository count.
    #[serde(default)]
    pub public_repos: Option<u64>,
    /// Public gist count.
    #[serde(default)]
    pub public_gists: Option<u64>,
    /// Followers count.
    #[serde(default)]
    pub followers: Option<u64>,
    /// Following count.
    #[serde(default)]
    pub following: Option<u64>,
    /// Private repository count; may be absent/unavailable for App tokens.
    #[serde(default)]
    pub total_private_repos: Option<u64>,
    /// Owned private repository count; may be absent/unavailable.
    #[serde(default)]
    pub owned_private_repos: Option<u64>,
    /// Account type (`User`, `Organization`, ...).
    #[serde(default, rename = "type")]
    pub account_type: Option<String>,
    /// Creation timestamp (ISO 8601).
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp (ISO 8601).
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Minimal user/owner object embedded in other resources.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SimpleUser {
    /// Login name.
    pub login: String,
    /// Numeric id.
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Avatar URL.
    #[serde(default)]
    pub avatar_url: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Account type.
    #[serde(default, rename = "type")]
    pub account_type: Option<String>,
    /// Site admin flag.
    #[serde(default)]
    pub site_admin: Option<bool>,
}

// ---------------------------------------------------------------------------
// Installations (A5/A6)
// ---------------------------------------------------------------------------

/// GitHub App installation accessible to the authenticated user.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Installation {
    /// Installation id.
    pub id: u64,
    /// Account (user or organization) where the App is installed.
    #[serde(default)]
    pub account: Option<SimpleUser>,
    /// `selected` or `all`.
    #[serde(default)]
    pub repository_selection: Option<String>,
    /// API URL for installation tokens (not called by this client).
    #[serde(default)]
    pub access_tokens_url: Option<String>,
    /// Repositories URL.
    #[serde(default)]
    pub repositories_url: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// App id.
    #[serde(default)]
    pub app_id: Option<u64>,
    /// App slug.
    #[serde(default)]
    pub app_slug: Option<String>,
    /// Target id.
    #[serde(default)]
    pub target_id: Option<u64>,
    /// Target type (`User`, `Organization`).
    #[serde(default)]
    pub target_type: Option<String>,
    /// Granted permissions map.
    #[serde(default)]
    pub permissions: HashMap<String, String>,
    /// Subscribed events.
    #[serde(default)]
    pub events: Vec<String>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Suspension timestamp, if suspended.
    #[serde(default)]
    pub suspended_at: Option<String>,
    /// User who suspended the installation.
    #[serde(default)]
    pub suspended_by: Option<SimpleUser>,
}

/// `GET /user/installations` page wrapper.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InstallationsPage {
    /// Total installations.
    #[serde(default)]
    pub total_count: u64,
    /// Installations on this page.
    #[serde(default)]
    pub installations: Vec<Installation>,
}

impl PagePayload for InstallationsPage {
    fn item_count(&self) -> usize {
        self.installations.len()
    }
}

/// `GET /user/installations/{id}/repositories` page wrapper.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct InstallationRepositoriesPage {
    /// Total accessible repositories.
    #[serde(default)]
    pub total_count: u64,
    /// Repository selection mode.
    #[serde(default)]
    pub repository_selection: Option<String>,
    /// Repositories on this page.
    #[serde(default)]
    pub repositories: Vec<Repository>,
}

impl PagePayload for InstallationRepositoriesPage {
    fn item_count(&self) -> usize {
        self.repositories.len()
    }
}

// ---------------------------------------------------------------------------
// Repositories (R1-R4)
// ---------------------------------------------------------------------------

/// Repository permissions as returned for accessible repositories.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct RepositoryPermissions {
    /// Admin permission.
    #[serde(default)]
    pub admin: Option<bool>,
    /// Maintain permission.
    #[serde(default)]
    pub maintain: Option<bool>,
    /// Push permission.
    #[serde(default)]
    pub push: Option<bool>,
    /// Triage permission.
    #[serde(default)]
    pub triage: Option<bool>,
    /// Pull (read) permission.
    #[serde(default)]
    pub pull: Option<bool>,
}

/// Repository DTO.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Repository {
    /// Repository id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Repository name.
    #[serde(default)]
    pub name: String,
    /// `owner/name`.
    #[serde(default)]
    pub full_name: String,
    /// Owner.
    #[serde(default)]
    pub owner: Option<SimpleUser>,
    /// Private flag.
    #[serde(default)]
    pub private: bool,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// Fork flag.
    #[serde(default)]
    pub fork: Option<bool>,
    /// API URL.
    #[serde(default)]
    pub url: Option<String>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Last push timestamp.
    #[serde(default)]
    pub pushed_at: Option<String>,
    /// Homepage.
    #[serde(default)]
    pub homepage: Option<String>,
    /// Stargazers.
    #[serde(default)]
    pub stargazers_count: Option<u64>,
    /// Watchers.
    #[serde(default)]
    pub watchers_count: Option<u64>,
    /// Primary language.
    #[serde(default)]
    pub language: Option<String>,
    /// Forks.
    #[serde(default)]
    pub forks_count: Option<u64>,
    /// Open issues count (includes PRs per GitHub semantics).
    #[serde(default)]
    pub open_issues_count: Option<u64>,
    /// Default branch.
    #[serde(default)]
    pub default_branch: Option<String>,
    /// Archived flag.
    #[serde(default)]
    pub archived: Option<bool>,
    /// Disabled flag.
    #[serde(default)]
    pub disabled: Option<bool>,
    /// Visibility (`public`, `private`, `internal`).
    #[serde(default)]
    pub visibility: Option<String>,
    /// Effective permissions.
    #[serde(default)]
    pub permissions: Option<RepositoryPermissions>,
    /// Topics.
    #[serde(default)]
    pub topics: Vec<String>,
    /// Issues enabled.
    #[serde(default)]
    pub has_issues: Option<bool>,
    /// Projects enabled.
    #[serde(default)]
    pub has_projects: Option<bool>,
    /// Pull requests enabled.
    #[serde(default)]
    pub has_pull_requests: Option<bool>,
}

// ---------------------------------------------------------------------------
// Events (E1-E3, R5)
// ---------------------------------------------------------------------------

/// Event actor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventActor {
    /// Actor id.
    pub id: u64,
    /// Login.
    pub login: String,
    /// Display login.
    #[serde(default)]
    pub display_login: Option<String>,
    /// Avatar URL.
    #[serde(default)]
    pub avatar_url: Option<String>,
}

/// Event repository.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EventRepo {
    /// Repository id.
    pub id: u64,
    /// `owner/name`.
    pub name: String,
    /// API URL.
    #[serde(default)]
    pub url: Option<String>,
}

/// GitHub event (`/users/{u}/events`, `/received_events`, `/repos/{o}/{r}/events`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitHubEvent {
    /// Event id (string in the API).
    pub id: String,
    /// Event type (`PushEvent`, `IssuesEvent`, ...).
    #[serde(rename = "type")]
    pub event_type: String,
    /// Actor.
    pub actor: EventActor,
    /// Repository.
    pub repo: EventRepo,
    /// Event payload (kept raw for domain mapping).
    #[serde(default)]
    pub payload: Value,
    /// Public flag.
    #[serde(default)]
    pub public: Option<bool>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Organization, when present.
    #[serde(default)]
    pub org: Option<SimpleUser>,
}

// ---------------------------------------------------------------------------
// Issues, comments, timeline, issue fields (I1-I7)
// ---------------------------------------------------------------------------

/// Issue/PR label.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Label {
    /// Label id.
    #[serde(default)]
    pub id: Option<u64>,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Name.
    pub name: String,
    /// Color.
    #[serde(default)]
    pub color: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
}

/// Milestone.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Milestone {
    /// Milestone id.
    #[serde(default)]
    pub id: Option<u64>,
    /// Number.
    #[serde(default)]
    pub number: Option<u64>,
    /// Title.
    #[serde(default)]
    pub title: Option<String>,
    /// State.
    #[serde(default)]
    pub state: Option<String>,
    /// Due date.
    #[serde(default)]
    pub due_on: Option<String>,
    /// Closed timestamp.
    #[serde(default)]
    pub closed_at: Option<String>,
}

/// Marker present on issue-list items that are actually pull requests.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct IssuePullRequestLink {
    /// API URL.
    #[serde(default)]
    pub url: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Merge timestamp.
    #[serde(default)]
    pub merged_at: Option<String>,
}

/// Selected option for an Issue Field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IssueFieldOption {
    /// Option id.
    #[serde(default)]
    pub id: Option<u64>,
    /// Option name (for example `High`).
    #[serde(default)]
    pub name: Option<String>,
    /// Option color.
    #[serde(default)]
    pub color: Option<String>,
}

/// Issue Field value attached to an issue (`issue_field_values`).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IssueFieldValue {
    /// Issue field id.
    #[serde(default)]
    pub issue_field_id: Option<u64>,
    /// Human-readable field name.
    #[serde(default)]
    pub issue_field_name: Option<String>,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Data type (`text`, `single_select`, `multi_select`, `number`, `date`).
    #[serde(default)]
    pub data_type: Option<String>,
    /// Raw value.
    #[serde(default)]
    pub value: Option<Value>,
    /// Selected option for `single_select` fields.
    #[serde(default)]
    pub single_select_option: Option<IssueFieldOption>,
    /// Selected options for `multi_select` fields.
    #[serde(default)]
    pub multi_select_options: Vec<IssueFieldOption>,
}

/// Issue DTO (also covers issue-list items; check `pull_request` to exclude PRs).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Issue {
    /// Issue id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Number inside the repository.
    #[serde(default)]
    pub number: u64,
    /// Title.
    #[serde(default)]
    pub title: String,
    /// Body.
    #[serde(default)]
    pub body: Option<String>,
    /// State (`open`/`closed`).
    #[serde(default)]
    pub state: String,
    /// State reason (`completed`, `not_planned`, `reopened`, ...).
    #[serde(default)]
    pub state_reason: Option<String>,
    /// Locked flag.
    #[serde(default)]
    pub locked: Option<bool>,
    /// Author.
    #[serde(default)]
    pub user: Option<SimpleUser>,
    /// Labels.
    #[serde(default)]
    pub labels: Vec<Label>,
    /// Assignees.
    #[serde(default)]
    pub assignees: Vec<SimpleUser>,
    /// Milestone.
    #[serde(default)]
    pub milestone: Option<Milestone>,
    /// Comment count.
    #[serde(default)]
    pub comments: Option<u64>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Close timestamp.
    #[serde(default)]
    pub closed_at: Option<String>,
    /// Closing user.
    #[serde(default)]
    pub closed_by: Option<SimpleUser>,
    /// Present when this item is a pull request (exclude from Issue metrics).
    #[serde(default)]
    pub pull_request: Option<IssuePullRequestLink>,
    /// Issue Fields values (Priority etc.).
    #[serde(default)]
    pub issue_field_values: Vec<IssueFieldValue>,
    /// API URL.
    #[serde(default)]
    pub url: Option<String>,
    /// Repository API URL.
    #[serde(default)]
    pub repository_url: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Author association.
    #[serde(default)]
    pub author_association: Option<String>,
    /// Draft flag (for PR-backed issue items).
    #[serde(default)]
    pub draft: Option<bool>,
}

/// Issue/PR timeline event.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TimelineEvent {
    /// Event id (numeric in timeline, may be absent).
    #[serde(default)]
    pub id: Option<u64>,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Event kind (`assigned`, `mentioned`, `review_requested`, ...).
    #[serde(default)]
    pub event: Option<String>,
    /// Actor.
    #[serde(default)]
    pub actor: Option<SimpleUser>,
    /// Created timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Updated timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Body (for commented/reviewed events).
    #[serde(default)]
    pub body: Option<String>,
    /// State (for reviewed/closed events).
    #[serde(default)]
    pub state: Option<String>,
    /// Review submission timestamp.
    #[serde(default)]
    pub submitted_at: Option<String>,
    /// Commit id.
    #[serde(default)]
    pub commit_id: Option<String>,
    /// Label.
    #[serde(default)]
    pub label: Option<Label>,
    /// Assignee.
    #[serde(default)]
    pub assignee: Option<SimpleUser>,
    /// Assigner.
    #[serde(default)]
    pub assigner: Option<SimpleUser>,
    /// Requested reviewer (direct user review request).
    #[serde(default)]
    pub requested_reviewer: Option<SimpleUser>,
    /// Requested team.
    #[serde(default)]
    pub requested_team: Option<Team>,
    /// Review requester.
    #[serde(default)]
    pub review_requester: Option<SimpleUser>,
    /// Milestone.
    #[serde(default)]
    pub milestone: Option<Milestone>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Source (for cross-references).
    #[serde(default)]
    pub source: Option<Value>,
    /// Unknown/extra fields preserved for future domain mapping.
    #[serde(flatten)]
    pub extra: serde_json::Map<String, Value>,
}

/// Issue/PR comment.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct IssueComment {
    /// Comment id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Body.
    #[serde(default)]
    pub body: Option<String>,
    /// Author.
    #[serde(default)]
    pub user: Option<SimpleUser>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Issue API URL.
    #[serde(default)]
    pub issue_url: Option<String>,
    /// Author association.
    #[serde(default)]
    pub author_association: Option<String>,
}

// ---------------------------------------------------------------------------
// Pull requests (P1-P5)
// ---------------------------------------------------------------------------

/// Team reference.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Team {
    /// Team id.
    #[serde(default)]
    pub id: Option<u64>,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Name.
    #[serde(default)]
    pub name: Option<String>,
    /// Slug.
    #[serde(default)]
    pub slug: Option<String>,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// Privacy (`closed`/`secret`).
    #[serde(default)]
    pub privacy: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
}

/// PR head/base reference.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct PullRequestRef {
    /// Label.
    #[serde(default)]
    pub label: Option<String>,
    /// Branch name.
    #[serde(default, rename = "ref")]
    pub ref_name: Option<String>,
    /// Commit SHA.
    #[serde(default)]
    pub sha: Option<String>,
    /// Branch owner.
    #[serde(default)]
    pub user: Option<SimpleUser>,
}

/// Pull request DTO.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PullRequest {
    /// PR id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Number.
    #[serde(default)]
    pub number: u64,
    /// Title.
    #[serde(default)]
    pub title: String,
    /// Body.
    #[serde(default)]
    pub body: Option<String>,
    /// State (`open`/`closed`).
    #[serde(default)]
    pub state: String,
    /// Draft flag.
    #[serde(default)]
    pub draft: bool,
    /// Merged flag.
    #[serde(default)]
    pub merged: bool,
    /// Merged timestamp.
    #[serde(default)]
    pub merged_at: Option<String>,
    /// Closed timestamp.
    #[serde(default)]
    pub closed_at: Option<String>,
    /// Created timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Updated timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Author.
    #[serde(default)]
    pub user: Option<SimpleUser>,
    /// Assignees.
    #[serde(default)]
    pub assignees: Vec<SimpleUser>,
    /// Direct user review requests.
    #[serde(default)]
    pub requested_reviewers: Vec<SimpleUser>,
    /// Team review requests (team membership cannot be resolved without `Members`).
    #[serde(default)]
    pub requested_teams: Vec<Team>,
    /// Labels.
    #[serde(default)]
    pub labels: Vec<Label>,
    /// Milestone.
    #[serde(default)]
    pub milestone: Option<Milestone>,
    /// Head ref.
    #[serde(default)]
    pub head: Option<PullRequestRef>,
    /// Base ref.
    #[serde(default)]
    pub base: Option<PullRequestRef>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// API URL.
    #[serde(default)]
    pub url: Option<String>,
    /// Comment count.
    #[serde(default)]
    pub comments: Option<u64>,
    /// Review comment count.
    #[serde(default)]
    pub review_comments: Option<u64>,
    /// Commit count.
    #[serde(default)]
    pub commits: Option<u64>,
    /// Additions.
    #[serde(default)]
    pub additions: Option<u64>,
    /// Deletions.
    #[serde(default)]
    pub deletions: Option<u64>,
    /// Changed files.
    #[serde(default)]
    pub changed_files: Option<u64>,
    /// Mergeable flag.
    #[serde(default)]
    pub mergeable: Option<bool>,
    /// Rebaseable flag.
    #[serde(default)]
    pub rebaseable: Option<bool>,
    /// Merged by.
    #[serde(default)]
    pub merged_by: Option<SimpleUser>,
    /// Author association.
    #[serde(default)]
    pub author_association: Option<String>,
}

/// Pull request review.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PullRequestReview {
    /// Review id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Reviewer.
    #[serde(default)]
    pub user: Option<SimpleUser>,
    /// Review body.
    #[serde(default)]
    pub body: Option<String>,
    /// Review state (`APPROVED`, `CHANGES_REQUESTED`, `COMMENTED`, `DISMISSED`, `PENDING`).
    #[serde(default)]
    pub state: Option<String>,
    /// Submission timestamp.
    #[serde(default)]
    pub submitted_at: Option<String>,
    /// Commit id.
    #[serde(default)]
    pub commit_id: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Author association.
    #[serde(default)]
    pub author_association: Option<String>,
}

/// Requested reviewers (`GET .../requested_reviewers`): direct users and teams.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RequestedReviewers {
    /// Directly requested users.
    #[serde(default)]
    pub users: Vec<SimpleUser>,
    /// Requested teams (membership not resolvable without `Members`).
    #[serde(default)]
    pub teams: Vec<Team>,
}

/// Pull request review comment.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PullRequestComment {
    /// Comment id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Body.
    #[serde(default)]
    pub body: Option<String>,
    /// Author.
    #[serde(default)]
    pub user: Option<SimpleUser>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Review id.
    #[serde(default)]
    pub pull_request_review_id: Option<u64>,
    /// File path.
    #[serde(default)]
    pub path: Option<String>,
    /// Diff hunk.
    #[serde(default)]
    pub diff_hunk: Option<String>,
    /// Commit id.
    #[serde(default)]
    pub commit_id: Option<String>,
    /// Reply target.
    #[serde(default)]
    pub in_reply_to_id: Option<u64>,
    /// Author association.
    #[serde(default)]
    pub author_association: Option<String>,
}

// ---------------------------------------------------------------------------
// Projects v2 (J1-J4; org/team only, personal projects are intentionally absent)
// ---------------------------------------------------------------------------

/// Text value in raw/HTML form used by Projects v2 options.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(untagged)]
pub enum RichText {
    /// Plain string form (tolerated for compatibility).
    Plain(String),
    /// Object form (`raw` + optional `html`).
    Rich {
        /// Raw text.
        raw: String,
        /// HTML form.
        #[serde(default)]
        html: Option<String>,
    },
}

impl RichText {
    /// Raw display text.
    pub fn raw(&self) -> &str {
        match self {
            Self::Plain(text) => text,
            Self::Rich { raw, .. } => raw,
        }
    }
}

/// Project v2 item content type.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum ProjectV2ContentType {
    /// Issue.
    Issue,
    /// Pull request.
    PullRequest,
    /// Draft issue.
    DraftIssue,
    /// Unknown future value (neutral).
    #[serde(other)]
    Unknown,
}

/// Organization Projects v2 project.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectV2 {
    /// Project id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Owner.
    #[serde(default)]
    pub owner: Option<SimpleUser>,
    /// Creator.
    #[serde(default)]
    pub creator: Option<SimpleUser>,
    /// Title.
    #[serde(default)]
    pub title: String,
    /// Description.
    #[serde(default)]
    pub description: Option<String>,
    /// Public flag.
    #[serde(default)]
    pub public: Option<bool>,
    /// Closed timestamp.
    #[serde(default)]
    pub closed_at: Option<String>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Project number (used in API paths).
    #[serde(default)]
    pub number: u64,
    /// Short description.
    #[serde(default)]
    pub short_description: Option<String>,
    /// Deletion timestamp.
    #[serde(default)]
    pub deleted_at: Option<String>,
    /// Deleting user.
    #[serde(default)]
    pub deleted_by: Option<SimpleUser>,
    /// State (`open`/`closed`); archived project mapping is decided in #17/#19.
    #[serde(default)]
    pub state: Option<String>,
    /// Template flag.
    #[serde(default)]
    pub is_template: Option<bool>,
}

/// Single-select option of a Projects v2 field.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectV2FieldOption {
    /// Option id.
    pub id: String,
    /// Display name.
    pub name: RichText,
    /// Description.
    #[serde(default)]
    pub description: Option<RichText>,
    /// Color.
    #[serde(default)]
    pub color: Option<String>,
}

/// Projects v2 field definition.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectV2Field {
    /// Field id.
    #[serde(default)]
    pub id: u64,
    /// Linked issue field id, when present.
    #[serde(default)]
    pub issue_field_id: Option<u64>,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Project API URL.
    #[serde(default)]
    pub project_url: Option<String>,
    /// Field name.
    #[serde(default)]
    pub name: String,
    /// Data type (`single_select`, `text`, ...).
    #[serde(default)]
    pub data_type: String,
    /// Options for select fields.
    #[serde(default)]
    pub options: Vec<ProjectV2FieldOption>,
    /// Extra configuration (for example iterations).
    #[serde(default)]
    pub configuration: Option<Value>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
}

/// Field value attached to a Projects v2 item.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectV2ItemFieldValue {
    /// Field id.
    #[serde(default)]
    pub id: Option<u64>,
    /// Field name.
    #[serde(default)]
    pub name: Option<String>,
    /// Data type.
    #[serde(default)]
    pub data_type: Option<String>,
    /// Raw value (object/string/array depending on type).
    #[serde(default)]
    pub value: Option<Value>,
}

/// Projects v2 item with content.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectV2Item {
    /// Item id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Project API URL.
    #[serde(default)]
    pub project_url: Option<String>,
    /// Content type.
    #[serde(default)]
    pub content_type: Option<ProjectV2ContentType>,
    /// Raw content (Issue/PR/DraftIssue object or null).
    #[serde(default)]
    pub content: Option<Value>,
    /// Creator.
    #[serde(default)]
    pub creator: Option<SimpleUser>,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Update timestamp.
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Archived timestamp (non-null for archived items).
    #[serde(default)]
    pub archived_at: Option<String>,
    /// Item API URL.
    #[serde(default)]
    pub item_url: Option<String>,
    /// Field values.
    #[serde(default)]
    pub fields: Vec<ProjectV2ItemFieldValue>,
}

// ---------------------------------------------------------------------------
// Search (E5/E6)
// ---------------------------------------------------------------------------

/// Search response wrapper.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchResult<T> {
    /// Total matches (GitHub caps accessible results at 1000).
    #[serde(default)]
    pub total_count: u64,
    /// True when GitHub says results are incomplete.
    #[serde(default)]
    pub incomplete_results: bool,
    /// Result items.
    #[serde(default)]
    pub items: Vec<T>,
}

impl<T> PagePayload for SearchResult<T> {
    fn item_count(&self) -> usize {
        self.items.len()
    }
}

// ---------------------------------------------------------------------------
// Rate limit (A9)
// ---------------------------------------------------------------------------

/// One rate-limit resource entry in `GET /rate_limit`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RateLimitInfo {
    /// Hourly/window limit.
    pub limit: u64,
    /// Remaining requests.
    pub remaining: u64,
    /// Reset instant (epoch seconds).
    pub reset: u64,
    /// Used requests, when present.
    #[serde(default)]
    pub used: Option<u64>,
    /// Resource name, when present.
    #[serde(default)]
    pub resource: Option<String>,
}

/// Rate-limit resources map from `GET /rate_limit`.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RateLimitResources {
    /// Core REST budget.
    #[serde(default)]
    pub core: Option<RateLimitInfo>,
    /// Search budget.
    #[serde(default)]
    pub search: Option<RateLimitInfo>,
    /// GraphQL points budget.
    #[serde(default)]
    pub graphql: Option<RateLimitInfo>,
    /// Additional resources preserved verbatim.
    #[serde(flatten)]
    pub extra: HashMap<String, RateLimitInfo>,
}

/// `GET /rate_limit` response. Auxiliary; response headers are authoritative.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RateLimitOverview {
    /// Resource snapshots.
    #[serde(default)]
    pub resources: RateLimitResources,
    /// Legacy `rate` object, when present.
    #[serde(default)]
    pub rate: Option<RateLimitInfo>,
}

// ---------------------------------------------------------------------------
// Releases (X3, #25 auxiliary)
// ---------------------------------------------------------------------------

/// Release DTO for update checks (#25). Notification + URL only.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Release {
    /// API URL.
    #[serde(default)]
    pub url: Option<String>,
    /// HTML URL.
    #[serde(default)]
    pub html_url: Option<String>,
    /// Release id.
    #[serde(default)]
    pub id: u64,
    /// Node id.
    #[serde(default)]
    pub node_id: Option<String>,
    /// Tag name.
    #[serde(default)]
    pub tag_name: String,
    /// Target commitish.
    #[serde(default)]
    pub target_commitish: Option<String>,
    /// Release name.
    #[serde(default)]
    pub name: Option<String>,
    /// Release notes.
    #[serde(default)]
    pub body: Option<String>,
    /// Draft flag.
    #[serde(default)]
    pub draft: bool,
    /// Prerelease flag.
    #[serde(default)]
    pub prerelease: bool,
    /// Creation timestamp.
    #[serde(default)]
    pub created_at: Option<String>,
    /// Publication timestamp.
    #[serde(default)]
    pub published_at: Option<String>,
    /// Author.
    #[serde(default)]
    pub author: Option<SimpleUser>,
}

// ---------------------------------------------------------------------------
// GraphQL contributions (E4 / C-ACT-02)
// ---------------------------------------------------------------------------

/// Contribution level; unknown future values map to `Unknown` (neutral).
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ContributionLevel {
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
    /// Unknown future value.
    #[serde(other)]
    Unknown,
}

/// One contribution day.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ContributionDay {
    /// Date (`YYYY-MM-DD`).
    pub date: String,
    /// Contribution count.
    #[serde(rename = "contributionCount")]
    pub contribution_count: u64,
    /// Contribution level.
    #[serde(rename = "contributionLevel", default)]
    pub contribution_level: Option<ContributionLevel>,
}

/// One contribution week.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ContributionWeek {
    /// Days in the week.
    #[serde(rename = "contributionDays", default)]
    pub contribution_days: Vec<ContributionDay>,
}

/// Contribution calendar.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ContributionCalendar {
    /// Total contributions in the period.
    #[serde(rename = "totalContributions", default)]
    pub total_contributions: u64,
    /// Weeks/days.
    #[serde(default)]
    pub weeks: Vec<ContributionWeek>,
}

/// Contributions collection for a period.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct ContributionsCollection {
    /// Calendar.
    #[serde(rename = "contributionCalendar", default)]
    pub contribution_calendar: ContributionCalendar,
    /// Years with contributions.
    #[serde(rename = "contributionYears", default)]
    pub contribution_years: Vec<i32>,
    /// Restricted contributions flag (private/internal requires `read:user`).
    #[serde(rename = "hasAnyRestrictedContributions", default)]
    pub has_any_restricted_contributions: Option<bool>,
    /// Earliest restricted contribution date.
    #[serde(rename = "earliestRestrictedContributionDate", default)]
    pub earliest_restricted_contribution_date: Option<String>,
    /// Latest restricted contribution date.
    #[serde(rename = "latestRestrictedContributionDate", default)]
    pub latest_restricted_contribution_date: Option<String>,
}

/// GraphQL `viewer`.
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct Viewer {
    /// Login.
    #[serde(default)]
    pub login: Option<String>,
    /// Contributions collection.
    #[serde(rename = "contributionsCollection", default)]
    pub contributions_collection: ContributionsCollection,
}

/// Typed data returned by [`CONTRIBUTIONS_QUERY`].
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContributionsData {
    /// Viewer.
    #[serde(default)]
    pub viewer: Viewer,
    /// GraphQL rate limit object.
    #[serde(rename = "rateLimit", default)]
    pub rate_limit: Option<GraphQlRateLimit>,
}

/// Read-only GraphQL query for the contribution calendar (E4).
pub const CONTRIBUTIONS_QUERY: &str = r#"
query ContributionCalendar($from: DateTime!, $to: DateTime!) {
  viewer {
    login
    contributionsCollection(from: $from, to: $to) {
      contributionCalendar {
        totalContributions
        weeks {
          contributionDays {
            date
            contributionCount
            contributionLevel
          }
        }
      }
      contributionYears
      hasAnyRestrictedContributions
      earliestRestrictedContributionDate
      latestRestrictedContributionDate
    }
  }
  rateLimit {
    limit
    remaining
    used
    resetAt
    cost
  }
}
"#;

/// Variables for [`CONTRIBUTIONS_QUERY`].
#[derive(Debug, Clone, Serialize)]
pub struct ContributionQueryVariables {
    /// ISO-8601 DateTime start.
    pub from: String,
    /// ISO-8601 DateTime end.
    pub to: String,
}

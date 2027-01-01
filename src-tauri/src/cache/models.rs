use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: i64,
    pub username: String,
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub html_url: Option<String>,
    pub email: Option<String>,
    pub bio: Option<String>,
    pub company: Option<String>,
    pub location: Option<String>,
    pub public_repos: i64,
    pub followers: i64,
    pub following: i64,
}

impl Account {
    pub fn new(id: i64, username: impl Into<String>) -> Self {
        Self {
            id,
            username: username.into(),
            name: None,
            avatar_url: None,
            html_url: None,
            email: None,
            bio: None,
            company: None,
            location: None,
            public_repos: 0,
            followers: 0,
            following: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub id: i64,
    pub account_id: i64,
    pub owner_login: String,
    pub name: String,
    pub full_name: String,
    pub description: Option<String>,
    pub html_url: String,
    pub private: bool,
    pub fork: bool,
    pub archived: bool,
    pub default_branch: Option<String>,
    pub language: Option<String>,
    pub stargazers_count: i64,
    pub forks_count: i64,
    pub open_issues_count: i64,
    pub pushed_at: Option<String>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub account_id: i64,
    pub number: i64,
    pub owner_login: String,
    pub owner_type: String,
    pub title: String,
    pub description: Option<String>,
    pub html_url: Option<String>,
    pub state: Option<String>,
    pub closed: bool,
    pub is_private: bool,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectItem {
    pub project_id: String,
    pub item_type: String,
    pub item_id: String,
    pub repository_id: Option<i64>,
    pub number: Option<i64>,
    pub status: Option<String>,
    pub priority: Option<i64>,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub id: i64,
    pub account_id: i64,
    pub repository_id: i64,
    pub number: i64,
    pub title: String,
    pub body: Option<String>,
    pub state: String,
    pub state_reason: Option<String>,
    pub html_url: String,
    pub author_login: Option<String>,
    pub assignees_json: String,
    pub labels_json: String,
    pub comments_count: i64,
    pub is_assigned_to_me: bool,
    pub created_at: String,
    pub updated_at: String,
    pub closed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    pub id: i64,
    pub account_id: i64,
    pub repository_id: i64,
    pub number: i64,
    pub title: String,
    pub body: Option<String>,
    pub state: String,
    pub draft: bool,
    pub merged: bool,
    pub html_url: String,
    pub author_login: Option<String>,
    pub head_ref: Option<String>,
    pub base_ref: Option<String>,
    pub requested_reviewers_json: String,
    pub labels_json: String,
    pub comments_count: i64,
    pub is_assigned_to_me: bool,
    pub is_review_requested: bool,
    pub created_at: String,
    pub updated_at: String,
    pub merged_at: Option<String>,
    pub closed_at: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivitySnapshot {
    pub account_id: i64,
    pub day: String,
    pub contribution_count: i64,
    pub level: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityEvent {
    pub id: String,
    pub account_id: i64,
    pub event_type: String,
    pub actor_login: Option<String>,
    pub repository_id: Option<i64>,
    pub repository_name: Option<String>,
    pub title: Option<String>,
    pub html_url: Option<String>,
    pub occurred_at: String,
    pub payload_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncMetadata {
    pub account_id: i64,
    pub resource: String,
    pub last_attempted_at: Option<String>,
    pub last_succeeded_at: Option<String>,
    pub cursor: Option<String>,
    pub etag: Option<String>,
    pub status: String,
    pub last_error: Option<String>,
    pub items_synced: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheSnapshot {
    pub account: Account,
    pub repositories: Vec<Repository>,
    pub projects: Vec<Project>,
    pub project_items: Vec<ProjectItem>,
    pub issues: Vec<Issue>,
    pub pull_requests: Vec<PullRequest>,
    pub activity_snapshots: Vec<ActivitySnapshot>,
    pub activity_events: Vec<ActivityEvent>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CacheReadSnapshot {
    pub schema_version: u32,
    pub account: Option<Account>,
    pub repositories: Vec<Repository>,
    pub projects: Vec<Project>,
    pub project_items: Vec<ProjectItem>,
    pub issues: Vec<Issue>,
    pub pull_requests: Vec<PullRequest>,
    pub activity_snapshots: Vec<ActivitySnapshot>,
    pub activity_events: Vec<ActivityEvent>,
    pub sync_metadata: Vec<SyncMetadata>,
}

impl CacheReadSnapshot {
    pub fn empty(schema_version: u32) -> Self {
        Self {
            schema_version,
            account: None,
            repositories: Vec::new(),
            projects: Vec::new(),
            project_items: Vec::new(),
            issues: Vec::new(),
            pull_requests: Vec::new(),
            activity_snapshots: Vec::new(),
            activity_events: Vec::new(),
            sync_metadata: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub entity_type: String,
    pub entity_id: String,
    pub title: String,
    pub snippet: String,
}

use github_api_client::Repository;
use serde::{Deserialize, Serialize};

use crate::common::{max_timestamp, non_empty, AccountType, AccountTypeKind, DataState};

/// Repository visibility preserved with unknown values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "raw", rename_all = "snake_case")]
pub enum RepositoryVisibility {
    /// Public repository.
    Public,
    /// Private repository.
    Private,
    /// Internal repository.
    Internal,
    /// Unknown future visibility, preserved verbatim.
    Unknown(String),
    /// Field was absent/null/empty.
    Missing,
}

impl RepositoryVisibility {
    fn from_raw(raw: Option<&str>) -> Self {
        match non_empty(raw) {
            Some(value) if value.eq_ignore_ascii_case("public") => Self::Public,
            Some(value) if value.eq_ignore_ascii_case("private") => Self::Private,
            Some(value) if value.eq_ignore_ascii_case("internal") => Self::Internal,
            Some(value) => Self::Unknown(value),
            None => Self::Missing,
        }
    }
}

/// Personal vs organization/work repository section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RepositoryWorkspace {
    /// Owned by a `User` account.
    Personal,
    /// Owned by an `Organization` account.
    Organization,
    /// Owner type is present but not mapped.
    Unknown,
    /// Owner type is missing; no guess is made.
    Missing,
}

/// Repository permissions as reported by GitHub.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryPermissionsView {
    /// Admin permission.
    pub admin: Option<bool>,
    /// Maintain permission.
    pub maintain: Option<bool>,
    /// Push permission.
    pub push: Option<bool>,
    /// Triage permission.
    pub triage: Option<bool>,
    /// Pull/read permission.
    pub pull: Option<bool>,
}

/// Mapped repository with reliable last-activity extraction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryView {
    /// Numeric repository id.
    pub id: u64,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// Owner login.
    pub owner_login: Option<String>,
    /// Owner type with raw value.
    pub owner_type: AccountType,
    /// Personal/organization classification.
    pub workspace: RepositoryWorkspace,
    /// Repository name.
    pub name: String,
    /// `owner/name`.
    pub full_name: String,
    /// Description.
    pub description: Option<String>,
    /// HTML URL only as provided by the API.
    pub html_url: Option<String>,
    /// Private flag from the API boolean.
    pub private: bool,
    /// Visibility enum with unknown preservation.
    pub visibility: RepositoryVisibility,
    /// Fork flag.
    pub fork: Option<bool>,
    /// Archived flag.
    pub archived: Option<bool>,
    /// Disabled flag.
    pub disabled: Option<bool>,
    /// Default branch.
    pub default_branch: Option<String>,
    /// Primary language.
    pub language: Option<String>,
    /// Stargazers counter.
    pub stargazers_count: Option<u64>,
    /// Forks counter.
    pub forks_count: Option<u64>,
    /// Open issues counter (GitHub semantics include PRs; never mixed with
    /// project Issue metrics).
    pub open_issues_count: Option<u64>,
    /// Last push timestamp (raw).
    pub pushed_at: Option<String>,
    /// Last update timestamp (raw).
    pub updated_at: Option<String>,
    /// Creation timestamp (raw).
    pub created_at: Option<String>,
    /// Latest reliable activity timestamp (`pushed_at`/`updated_at`).
    ///
    /// `None` means no reliable activity timestamp: UI renders No data and
    /// sorting uses the stable `full_name` tie-breaker.
    pub last_activity_at: Option<String>,
    /// Topics.
    pub topics: Vec<String>,
    /// Issues enabled flag.
    pub has_issues: Option<bool>,
    /// Pull requests enabled flag.
    pub has_pull_requests: Option<bool>,
    /// Projects enabled flag.
    pub has_projects: Option<bool>,
    /// Permissions, when present.
    pub permissions: Option<RepositoryPermissionsView>,
    /// Data availability for repository metadata.
    pub data_state: DataState,
}

/// Map a repository DTO without inventing activity/owner type.
pub fn map_repository(repository: &Repository) -> RepositoryView {
    let owner_login = repository
        .owner
        .as_ref()
        .and_then(|owner| non_empty(Some(owner.login.as_str())));
    let owner_type = AccountType::from_raw(
        repository
            .owner
            .as_ref()
            .and_then(|owner| owner.account_type.as_deref()),
    );
    let workspace = match owner_type.kind {
        AccountTypeKind::User => RepositoryWorkspace::Personal,
        AccountTypeKind::Organization => RepositoryWorkspace::Organization,
        AccountTypeKind::Unknown => RepositoryWorkspace::Unknown,
        AccountTypeKind::Missing => RepositoryWorkspace::Missing,
    };
    let pushed_at = non_empty(repository.pushed_at.as_deref());
    let updated_at = non_empty(repository.updated_at.as_deref());
    let last_activity_at = max_timestamp(&[pushed_at.as_deref(), updated_at.as_deref()]);
    let permissions =
        repository
            .permissions
            .as_ref()
            .map(|permissions| RepositoryPermissionsView {
                admin: permissions.admin,
                maintain: permissions.maintain,
                push: permissions.push,
                triage: permissions.triage,
                pull: permissions.pull,
            });
    let data_state = if repository.id == 0 || repository.full_name.trim().is_empty() {
        DataState::NoData
    } else {
        DataState::Available
    };

    RepositoryView {
        id: repository.id,
        node_id: non_empty(repository.node_id.as_deref()),
        owner_login,
        owner_type,
        workspace,
        name: repository.name.trim().to_string(),
        full_name: repository.full_name.trim().to_string(),
        description: non_empty(repository.description.as_deref()),
        html_url: non_empty(repository.html_url.as_deref()),
        private: repository.private,
        visibility: RepositoryVisibility::from_raw(repository.visibility.as_deref()),
        fork: repository.fork,
        archived: repository.archived,
        disabled: repository.disabled,
        default_branch: non_empty(repository.default_branch.as_deref()),
        language: non_empty(repository.language.as_deref()),
        stargazers_count: repository.stargazers_count,
        forks_count: repository.forks_count,
        open_issues_count: repository.open_issues_count,
        pushed_at,
        updated_at,
        created_at: non_empty(repository.created_at.as_deref()),
        last_activity_at,
        topics: repository.topics.clone(),
        has_issues: repository.has_issues,
        has_pull_requests: repository.has_pull_requests,
        has_projects: repository.has_projects,
        permissions,
        data_state,
    }
}

/// Sort repositories by latest reliable activity descending.
///
/// Ties and repositories without reliable activity use `full_name` ascending
/// as the stable tie-breaker; missing activity is never fabricated.
pub fn sort_repositories_by_activity(repositories: &mut [RepositoryView]) {
    repositories.sort_by(|left, right| {
        let left_activity = crate::parse_timestamp(left.last_activity_at.as_deref());
        let right_activity = crate::parse_timestamp(right.last_activity_at.as_deref());
        use std::cmp::Ordering;
        let by_activity = match (left_activity, right_activity) {
            (Some(left), Some(right)) => right.cmp(&left),
            (Some(_), None) => Ordering::Less,
            (None, Some(_)) => Ordering::Greater,
            (None, None) => Ordering::Equal,
        };
        by_activity.then_with(|| left.full_name.cmp(&right.full_name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_api_client::{RepositoryPermissions, SimpleUser};

    fn repo(
        id: u64,
        full_name: &str,
        owner_type: Option<&str>,
        pushed_at: Option<&str>,
        updated_at: Option<&str>,
    ) -> Repository {
        Repository {
            id,
            node_id: Some(format!("R_{id}")),
            name: full_name.split('/').nth(1).unwrap_or(full_name).to_string(),
            full_name: full_name.to_string(),
            owner: Some(SimpleUser {
                login: full_name.split('/').next().unwrap_or("owner").to_string(),
                id: 7,
                node_id: None,
                avatar_url: None,
                html_url: None,
                account_type: owner_type.map(str::to_string),
                site_admin: None,
            }),
            private: false,
            html_url: Some(format!("https://github.com/{full_name}")),
            description: None,
            fork: Some(false),
            url: None,
            created_at: None,
            updated_at: updated_at.map(str::to_string),
            pushed_at: pushed_at.map(str::to_string),
            homepage: None,
            stargazers_count: Some(0),
            watchers_count: None,
            language: None,
            forks_count: None,
            open_issues_count: None,
            default_branch: Some("main".to_string()),
            archived: Some(false),
            disabled: Some(false),
            visibility: Some("public".to_string()),
            permissions: Some(RepositoryPermissions {
                admin: Some(false),
                maintain: None,
                push: None,
                triage: None,
                pull: Some(true),
            }),
            topics: vec![],
            has_issues: Some(true),
            has_projects: Some(true),
            has_pull_requests: Some(true),
        }
    }

    #[test]
    fn last_activity_uses_latest_reliable_push_or_update() {
        let both = map_repository(&repo(
            1,
            "octo/hello",
            Some("User"),
            Some("2027-01-01T10:00:00Z"),
            Some("2027-01-03T10:00:00Z"),
        ));
        assert_eq!(
            both.last_activity_at.as_deref(),
            Some("2027-01-03T10:00:00Z")
        );

        let only_push = map_repository(&repo(
            2,
            "octo/hello",
            Some("Organization"),
            Some("2027-01-02T10:00:00Z"),
            None,
        ));
        assert_eq!(
            only_push.last_activity_at.as_deref(),
            Some("2027-01-02T10:00:00Z")
        );
        assert_eq!(only_push.workspace, RepositoryWorkspace::Organization);

        let missing = map_repository(&repo(3, "octo/hello", None, Some("not-a-date"), None));
        assert_eq!(missing.last_activity_at, None);
        assert_eq!(missing.workspace, RepositoryWorkspace::Missing);
        assert_eq!(missing.owner_type.kind, AccountTypeKind::Missing);
        assert_eq!(missing.data_state, DataState::Available);
    }

    #[test]
    fn unknown_visibility_is_preserved_and_sorting_is_stable() {
        let mut repository = repo(4, "octo/hello", Some("User"), None, None);
        repository.visibility = Some("internal_future".to_string());
        let mapped = map_repository(&repository);
        assert_eq!(
            mapped.visibility,
            RepositoryVisibility::Unknown("internal_future".to_string())
        );

        let mut repositories = vec![
            map_repository(&repo(1, "octo/beta", Some("User"), None, None)),
            map_repository(&repo(
                2,
                "octo/alpha",
                Some("User"),
                Some("2027-01-03T10:00:00Z"),
                None,
            )),
            map_repository(&repo(3, "octo/alpha-org", Some("Organization"), None, None)),
            map_repository(&repo(
                4,
                "octo/gamma",
                Some("User"),
                Some("2027-01-01T10:00:00Z"),
                None,
            )),
        ];
        sort_repositories_by_activity(&mut repositories);
        let names: Vec<&str> = repositories
            .iter()
            .map(|repository| repository.full_name.as_str())
            .collect();
        assert_eq!(
            names,
            vec!["octo/alpha", "octo/gamma", "octo/alpha-org", "octo/beta"]
        );
    }
}

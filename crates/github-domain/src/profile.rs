use std::collections::BTreeMap;

use github_api_client::{GitHubUser, Installation};
use serde::{Deserialize, Serialize};

use crate::common::{non_empty, AccountType, DataState};

/// GitHub App repository-selection mode preserved with unknown values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "raw", rename_all = "snake_case")]
pub enum RepositorySelection {
    /// App is installed on all repositories.
    All,
    /// App is installed on selected repositories.
    Selected,
    /// Unknown future selection value, preserved verbatim.
    Unknown(String),
    /// Field was absent/null/empty.
    Missing,
}

impl RepositorySelection {
    fn from_raw(raw: Option<&str>) -> Self {
        match non_empty(raw) {
            Some(value) if value.eq_ignore_ascii_case("all") => Self::All,
            Some(value) if value.eq_ignore_ascii_case("selected") => Self::Selected,
            Some(value) => Self::Unknown(value),
            None => Self::Missing,
        }
    }
}

/// Mapped profile data from `GET /user` or `GET /users/{username}`.
///
/// Optional fields stay `None` when GitHub does not provide them; counters
/// are never coerced to zero.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProfileView {
    /// Numeric GitHub user id.
    pub account_id: u64,
    /// Login name (empty when absent in a partial payload).
    pub login: String,
    /// Display name.
    pub display_name: Option<String>,
    /// Avatar URL.
    pub avatar_url: Option<String>,
    /// Profile HTML URL (only as provided by the API).
    pub html_url: Option<String>,
    /// Bio.
    pub bio: Option<String>,
    /// Company.
    pub company: Option<String>,
    /// Location.
    pub location: Option<String>,
    /// Public email.
    pub email: Option<String>,
    /// Blog URL.
    pub blog: Option<String>,
    /// Classified account type with raw value.
    pub account_type: AccountType,
    /// Public repository counter (`None` = No data, distinct from 0).
    pub public_repos: Option<u64>,
    /// Total private repository counter (`None` = unavailable/No data).
    pub total_private_repos: Option<u64>,
    /// Owned private repository counter (`None` = unavailable/No data).
    pub owned_private_repos: Option<u64>,
    /// Followers counter.
    pub followers: Option<u64>,
    /// Following counter.
    pub following: Option<u64>,
    /// Public gists counter.
    pub public_gists: Option<u64>,
    /// Creation timestamp (raw RFC 3339).
    pub created_at: Option<String>,
    /// Update timestamp (raw RFC 3339).
    pub updated_at: Option<String>,
    /// Overall profile state: `Partial` when a required counter is limited
    /// (for example `total_private_repos` unavailable for an App token).
    pub data_state: DataState,
}

impl ProfileView {
    /// Public repository count state (0 is data, `None` is No data).
    pub fn public_repos_state(&self) -> DataState {
        if self.public_repos.is_some() {
            DataState::Available
        } else {
            DataState::NoData
        }
    }

    /// Private repository count state (`None` = No data/limited).
    pub fn private_repos_state(&self) -> DataState {
        if self.total_private_repos.is_some() {
            DataState::Available
        } else {
            DataState::NoData
        }
    }
}

/// Map a GitHub user DTO into a profile view.
pub fn map_profile(user: &GitHubUser) -> ProfileView {
    let login = user.login.trim().to_string();
    let account_type = AccountType::from_raw(user.account_type.as_deref());
    let public_repos = user.public_repos;
    let total_private_repos = user.total_private_repos;
    let data_state = if login.is_empty() || user.id == 0 {
        DataState::NoData
    } else if public_repos.is_none() || total_private_repos.is_none() {
        DataState::Partial
    } else {
        DataState::Available
    };

    ProfileView {
        account_id: user.id,
        login,
        display_name: non_empty(user.name.as_deref()),
        avatar_url: non_empty(user.avatar_url.as_deref()),
        html_url: non_empty(user.html_url.as_deref()),
        bio: non_empty(user.bio.as_deref()),
        company: non_empty(user.company.as_deref()),
        location: non_empty(user.location.as_deref()),
        email: non_empty(user.email.as_deref()),
        blog: non_empty(user.blog.as_deref()),
        account_type,
        public_repos,
        total_private_repos,
        owned_private_repos: user.owned_private_repos,
        followers: user.followers,
        following: user.following,
        public_gists: user.public_gists,
        created_at: non_empty(user.created_at.as_deref()),
        updated_at: non_empty(user.updated_at.as_deref()),
        data_state,
    }
}

/// Mapped GitHub App installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallationView {
    /// Stable installation id.
    pub installation_id: u64,
    /// Account login where the App is installed.
    pub account_login: Option<String>,
    /// Classified account type with raw value.
    pub account_type: AccountType,
    /// Repository selection mode.
    pub repository_selection: RepositorySelection,
    /// Granted permissions preserved verbatim (`permission -> level`).
    pub permissions: BTreeMap<String, String>,
    /// True when GitHub reports a suspension timestamp.
    pub suspended: bool,
    /// Raw suspension timestamp.
    pub suspended_at: Option<String>,
}

/// Map an installation DTO without inferring missing permissions/selection.
pub fn map_installation(installation: &Installation) -> InstallationView {
    let account_login = installation
        .account
        .as_ref()
        .and_then(|account| non_empty(Some(account.login.as_str())));
    let account_type = AccountType::from_raw(
        installation
            .account
            .as_ref()
            .and_then(|account| account.account_type.as_deref()),
    );
    let suspended_at = non_empty(installation.suspended_at.as_deref());
    let permissions = installation
        .permissions
        .iter()
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();

    InstallationView {
        installation_id: installation.id,
        account_login,
        account_type,
        repository_selection: RepositorySelection::from_raw(
            installation.repository_selection.as_deref(),
        ),
        permissions,
        suspended: suspended_at.is_some(),
        suspended_at,
    }
}

/// Installations overview for onboarding (`GET /user/installations`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstallationOverview {
    /// Mapped installations.
    pub installations: Vec<InstallationView>,
    /// True when the installation list is empty and onboarding must show the
    /// install step/limitation instead of inventing private access.
    pub requires_installation: bool,
}

/// Map an installations list; empty list maps to the install step.
pub fn map_installations(installations: &[Installation]) -> InstallationOverview {
    InstallationOverview {
        installations: installations.iter().map(map_installation).collect(),
        requires_installation: installations.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_keeps_missing_private_counter_as_no_data_not_zero() {
        let mut user = GitHubUser {
            login: "octocat".to_string(),
            id: 42,
            node_id: None,
            avatar_url: Some("https://avatars.example/octocat.png".to_string()),
            html_url: Some("https://github.com/octocat".to_string()),
            name: Some("The Octocat".to_string()),
            company: None,
            blog: None,
            location: None,
            email: None,
            bio: Some("Synthetic bio".to_string()),
            twitter_username: None,
            public_repos: Some(0),
            public_gists: None,
            followers: None,
            following: None,
            total_private_repos: None,
            owned_private_repos: None,
            account_type: Some("User".to_string()),
            created_at: None,
            updated_at: None,
        };
        let view = map_profile(&user);
        assert_eq!(view.public_repos, Some(0));
        assert_eq!(view.total_private_repos, None);
        assert_eq!(view.private_repos_state(), DataState::NoData);
        assert_eq!(view.data_state, DataState::Partial);
        assert_eq!(view.account_type.kind, crate::AccountTypeKind::User);

        user.total_private_repos = Some(0);
        let view = map_profile(&user);
        assert_eq!(view.total_private_repos, Some(0));
        assert_eq!(view.private_repos_state(), DataState::Available);
        assert_eq!(view.data_state, DataState::Available);
    }

    #[test]
    fn empty_installations_request_the_install_step() {
        let overview = map_installations(&[]);
        assert!(overview.requires_installation);
        assert!(overview.installations.is_empty());
    }
}

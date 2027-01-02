use std::collections::{HashMap, HashSet};

use github_api_client::{
    Issue, ProjectV2, ProjectV2ContentType, ProjectV2Field, ProjectV2Item, ProjectV2ItemFieldValue,
    PullRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::common::{
    canonical_date, non_empty, parse_calendar_date, valid_timestamp, value_text, AccountType,
    AccountTypeKind,
};
use crate::issue::{map_issue, IssueView};
use crate::priority::{merge_priorities, priority_from_project_fields, PriorityMapping};
use crate::pull_request::{map_embedded_pull_request, PullRequestView};

/// Project state with unknown values preserved; never treated as completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "raw", rename_all = "snake_case")]
pub enum ProjectState {
    /// `open`.
    Open,
    /// `closed`.
    Closed,
    /// Unknown future state, preserved verbatim.
    Unknown(String),
    /// State missing/empty.
    Missing,
}

impl ProjectState {
    /// Classify a raw GitHub project state.
    pub fn from_raw(raw: Option<&str>) -> Self {
        match non_empty(raw) {
            Some(value) if value.eq_ignore_ascii_case("open") => Self::Open,
            Some(value) if value.eq_ignore_ascii_case("closed") => Self::Closed,
            Some(value) => Self::Unknown(value),
            None => Self::Missing,
        }
    }

    /// True only for reliably recognized `closed`.
    pub fn is_closed_reliably(&self) -> bool {
        matches!(self, Self::Closed)
    }
}

/// Mapped Projects v2 project.
///
/// The REST Project v2 DTO has no dedicated `archived` field; `state=closed`
/// is the documented reliable closure signal, while unknown/missing states are
/// never hidden as closed. Item-level `archived_at` is mapped on
/// [`ProjectItemView`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectView {
    /// Stable project identity (node id, numeric id or owner+number).
    pub id: String,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// Project number.
    pub number: u64,
    /// Owner login.
    pub owner_login: Option<String>,
    /// Owner account type with raw value.
    pub owner_type: AccountType,
    /// Title.
    pub title: String,
    /// Description.
    pub description: Option<String>,
    /// Short description.
    pub short_description: Option<String>,
    /// GitHub project URL derived only from available owner type/login/number.
    pub url: Option<String>,
    /// Public flag.
    pub public: Option<bool>,
    /// Project state.
    pub state: ProjectState,
    /// Closed timestamp (raw).
    pub closed_at: Option<String>,
    /// Creation timestamp (raw).
    pub created_at: Option<String>,
    /// Update timestamp (raw).
    pub updated_at: Option<String>,
    /// Template flag.
    pub is_template: Option<bool>,
    /// Hidden from the default list (true only for reliably closed projects).
    pub hidden_by_default: bool,
}

/// Single-select option of a Projects v2 field.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFieldOptionView {
    /// Option id.
    pub id: Option<String>,
    /// Option display name.
    pub name: Option<String>,
    /// Option description.
    pub description: Option<String>,
    /// Option color.
    pub color: Option<String>,
}

/// Mapped Projects v2 field definition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectFieldView {
    /// Numeric field id (`None` when absent/zero).
    pub id: Option<u64>,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// Field name.
    pub name: Option<String>,
    /// Field data type (`single_select`, `text`, ...).
    pub data_type: Option<String>,
    /// Select options.
    pub options: Vec<ProjectFieldOptionView>,
}

/// Resolves item field names/data types/option names from project field
/// definitions when the item payload omits them.
#[derive(Debug, Clone, Default)]
pub struct ProjectFieldCatalog {
    fields_by_id: HashMap<u64, ProjectFieldView>,
    options_by_field: HashMap<(u64, String), String>,
}

impl ProjectFieldCatalog {
    /// Build a catalog from field definitions.
    pub fn from_fields(fields: &[ProjectV2Field]) -> Self {
        let mut catalog = Self::default();
        for field in fields {
            let mapped = map_project_field(field);
            let Some(field_id) = mapped.id else {
                continue;
            };
            for option in &mapped.options {
                if let (Some(option_id), Some(option_name)) = (&option.id, &option.name) {
                    catalog
                        .options_by_field
                        .insert((field_id, option_id.clone()), option_name.clone());
                }
            }
            catalog.fields_by_id.insert(field_id, mapped);
        }
        catalog
    }

    /// Field definition by numeric id.
    pub fn field_by_id(&self, field_id: u64) -> Option<&ProjectFieldView> {
        self.fields_by_id.get(&field_id)
    }

    /// Option display name by field id and option id.
    pub fn option_name(&self, field_id: u64, option_id: &str) -> Option<&str> {
        self.options_by_field
            .get(&(field_id, option_id.to_string()))
            .map(String::as_str)
    }
}

/// Mapped Projects v2 item field value.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectItemFieldView {
    /// Field id.
    pub field_id: Option<u64>,
    /// Field name (from the item or catalog).
    pub field_name: Option<String>,
    /// Field data type.
    pub data_type: Option<String>,
    /// Raw API value preserved verbatim for unknown shapes.
    pub raw: Option<Value>,
    /// Tolerant display text extracted from the value/catalog.
    pub text: Option<String>,
}

/// Projects v2 item content classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProjectItemKind {
    /// Real GitHub Issue.
    Issue,
    /// Pull Request.
    PullRequest,
    /// Draft Issue (never counted in Issue metrics).
    DraftIssue,
    /// Unknown future content type (preserved raw when available).
    Unknown,
    /// Content type missing/null.
    Missing,
}

/// Mapped Projects v2 item.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectItemView {
    /// Stable item id (node id or numeric id, empty when unavailable).
    pub id: String,
    /// GraphQL node id.
    pub node_id: Option<String>,
    /// Owning project identity supplied by the caller/catalog context.
    pub project_id: Option<String>,
    /// Project API URL as provided by the API.
    pub project_url: Option<String>,
    /// Content type classification.
    pub content_type: ProjectItemKind,
    /// Raw unknown content type (`__typename`) when available.
    pub content_type_raw: Option<String>,
    /// GitHub node id of the linked Issue/PR content.
    pub content_node_id: Option<String>,
    /// Content number.
    pub content_number: Option<u64>,
    /// Content title.
    pub content_title: Option<String>,
    /// Content HTML URL only when present in the API payload.
    pub content_url: Option<String>,
    /// Embedded Issue mapped via the shared Issue mapping.
    pub embedded_issue: Option<Box<IssueView>>,
    /// Embedded Pull Request mapped via the shared PR mapping.
    pub embedded_pull_request: Option<Box<PullRequestView>>,
    /// Raw `archived_at` timestamp.
    pub archived_at: Option<String>,
    /// True only when `archived_at` is a valid RFC 3339 timestamp.
    pub is_archived: bool,
    /// Creation timestamp (raw).
    pub created_at: Option<String>,
    /// Update timestamp (raw).
    pub updated_at: Option<String>,
    /// Mapped field values.
    pub fields: Vec<ProjectItemFieldView>,
    /// Unambiguous `Status` field value (display-only, never progress).
    pub status: Option<ProjectItemFieldView>,
    /// Reliable `Date` field value (`YYYY-MM-DD`).
    pub due_date: Option<String>,
    /// Priority mapped conservatively from project and embedded issue fields.
    pub priority: PriorityMapping,
}

impl ProjectItemView {
    /// Stable linked-issue identity for project membership/dedup.
    pub fn issue_key(&self) -> Option<String> {
        if let Some(issue) = &self.embedded_issue {
            return Some(issue.dedup_key());
        }
        self.content_node_id.clone()
    }

    /// Best available link from API data only.
    pub fn html_url(&self) -> Option<&str> {
        self.content_url.as_deref().or_else(|| {
            self.embedded_issue
                .as_ref()
                .and_then(|issue| issue.html_url.as_deref())
                .or_else(|| {
                    self.embedded_pull_request
                        .as_ref()
                        .and_then(|pr| pr.html_url.as_deref())
                })
        })
    }
}

/// Map a Projects v2 field definition.
pub fn map_project_field(field: &ProjectV2Field) -> ProjectFieldView {
    ProjectFieldView {
        id: (field.id > 0).then_some(field.id),
        node_id: non_empty(field.node_id.as_deref()),
        name: non_empty(Some(field.name.as_str())),
        data_type: non_empty(Some(field.data_type.as_str())),
        options: field
            .options
            .iter()
            .map(|option| ProjectFieldOptionView {
                id: non_empty(Some(option.id.as_str())),
                name: non_empty(Some(option.name.raw())),
                description: option
                    .description
                    .as_ref()
                    .and_then(|description| non_empty(Some(description.raw()))),
                color: non_empty(option.color.as_deref()),
            })
            .collect(),
    }
}

/// Map a Projects v2 project.
pub fn map_project(project: &ProjectV2) -> ProjectView {
    let owner_login = project
        .owner
        .as_ref()
        .and_then(|owner| non_empty(Some(owner.login.as_str())));
    let owner_type = AccountType::from_raw(
        project
            .owner
            .as_ref()
            .and_then(|owner| owner.account_type.as_deref()),
    );
    let state = ProjectState::from_raw(project.state.as_deref());
    let hidden_by_default = state.is_closed_reliably();
    let id = non_empty(project.node_id.as_deref()).unwrap_or_else(|| {
        if project.id > 0 {
            format!("id:{}", project.id)
        } else if let (Some(login), true) = (owner_login.as_deref(), project.number > 0) {
            format!("{login}#{}", project.number)
        } else {
            String::new()
        }
    });
    let url = project_url(&owner_type, owner_login.as_deref(), project.number);

    ProjectView {
        id,
        node_id: non_empty(project.node_id.as_deref()),
        number: project.number,
        owner_login,
        owner_type,
        title: project.title.trim().to_string(),
        description: non_empty(project.description.as_deref()),
        short_description: non_empty(project.short_description.as_deref()),
        url,
        public: project.public,
        state,
        closed_at: non_empty(project.closed_at.as_deref()),
        created_at: non_empty(project.created_at.as_deref()),
        updated_at: non_empty(project.updated_at.as_deref()),
        is_template: project.is_template,
        hidden_by_default,
    }
}

fn project_url(owner_type: &AccountType, owner_login: Option<&str>, number: u64) -> Option<String> {
    let login = owner_login?;
    if number == 0 {
        return None;
    }
    match owner_type.kind {
        AccountTypeKind::User => Some(format!(
            "https://github.com/users/{login}/projects/{number}"
        )),
        AccountTypeKind::Organization => {
            Some(format!("https://github.com/orgs/{login}/projects/{number}"))
        }
        AccountTypeKind::Unknown | AccountTypeKind::Missing => None,
    }
}

/// Map a Projects v2 item using field definitions and optional context.
pub fn map_project_item(
    item: &ProjectV2Item,
    catalog: &ProjectFieldCatalog,
    project_id: Option<&str>,
    viewer_login: Option<&str>,
) -> ProjectItemView {
    let content = item.content.as_ref().filter(|value| !value.is_null());
    let content_typename =
        content.and_then(|value| non_empty(crate::common::json_str(value, &["__typename"])));
    let (content_type, content_type_raw) = match item.content_type {
        Some(ProjectV2ContentType::Issue) => (ProjectItemKind::Issue, Some("Issue".to_string())),
        Some(ProjectV2ContentType::PullRequest) => (
            ProjectItemKind::PullRequest,
            Some("PullRequest".to_string()),
        ),
        Some(ProjectV2ContentType::DraftIssue) => {
            (ProjectItemKind::DraftIssue, Some("DraftIssue".to_string()))
        }
        Some(ProjectV2ContentType::Unknown) => (ProjectItemKind::Unknown, content_typename),
        None => (ProjectItemKind::Missing, content_typename),
    };

    let mut content_node_id =
        content.and_then(|value| non_empty(crate::common::json_str(value, &["node_id"])));
    let content_number = content.and_then(|value| crate::common::json_u64(value, &["number"]));
    let content_title =
        content.and_then(|value| non_empty(crate::common::json_str(value, &["title"])));
    let content_url =
        content.and_then(|value| non_empty(crate::common::json_str(value, &["html_url"])));

    let embedded_issue = if content_type == ProjectItemKind::Issue {
        content
            .and_then(|value| serde_json::from_value::<Issue>(value.clone()).ok())
            .and_then(|issue| map_issue(&issue, viewer_login))
            .map(Box::new)
    } else {
        None
    };
    let embedded_pull_request = if content_type == ProjectItemKind::PullRequest {
        content
            .and_then(|value| serde_json::from_value::<PullRequest>(value.clone()).ok())
            .map(|pull_request| Box::new(map_embedded_pull_request(&pull_request, viewer_login)))
    } else {
        None
    };
    if content_node_id.is_none() {
        content_node_id = embedded_issue
            .as_ref()
            .and_then(|issue| issue.node_id.clone())
            .or_else(|| {
                embedded_pull_request
                    .as_ref()
                    .and_then(|pr| pr.node_id.clone())
            });
    }

    let fields: Vec<ProjectItemFieldView> = item
        .fields
        .iter()
        .map(|field| map_item_field(field, catalog))
        .collect();

    let status = unambiguous_field(&fields, "status");
    let due_date = unambiguous_date(&fields);
    let project_priority = priority_from_project_fields(&fields);
    let embedded_priority = embedded_issue
        .as_ref()
        .map(|issue| &issue.priority)
        .or_else(|| {
            embedded_pull_request
                .as_ref()
                .map(|pull_request| &pull_request.priority)
        });
    let priority = match embedded_priority {
        Some(embedded) => merge_priorities(&[&project_priority, embedded]),
        None => project_priority,
    };
    let archived_at = valid_timestamp(item.archived_at.as_deref());
    let id = non_empty(item.node_id.as_deref()).unwrap_or_else(|| {
        if item.id > 0 {
            item.id.to_string()
        } else {
            String::new()
        }
    });

    ProjectItemView {
        id,
        node_id: non_empty(item.node_id.as_deref()),
        project_id: non_empty(project_id),
        project_url: non_empty(item.project_url.as_deref()),
        content_type,
        content_type_raw,
        content_node_id,
        content_number,
        content_title,
        content_url,
        embedded_issue,
        embedded_pull_request,
        is_archived: archived_at.is_some(),
        archived_at,
        created_at: non_empty(item.created_at.as_deref()),
        updated_at: non_empty(item.updated_at.as_deref()),
        fields,
        status,
        due_date,
        priority,
    }
}

/// Map a page/list of Projects v2 items with one shared field catalog.
pub fn map_project_items(
    project_id: Option<&str>,
    items: &[ProjectV2Item],
    fields: &[ProjectV2Field],
    viewer_login: Option<&str>,
) -> Vec<ProjectItemView> {
    let catalog = ProjectFieldCatalog::from_fields(fields);
    items
        .iter()
        .map(|item| map_project_item(item, &catalog, project_id, viewer_login))
        .collect()
}

fn map_item_field(
    field: &ProjectV2ItemFieldValue,
    catalog: &ProjectFieldCatalog,
) -> ProjectItemFieldView {
    let field_id = field.id.filter(|id| *id > 0);
    let catalog_field = field_id.and_then(|id| catalog.field_by_id(id));
    let field_name = non_empty(field.name.as_deref())
        .or_else(|| catalog_field.and_then(|field| field.name.clone()));
    let data_type = non_empty(field.data_type.as_deref())
        .or_else(|| catalog_field.and_then(|field| field.data_type.clone()));
    let text = field
        .value
        .as_ref()
        .and_then(value_text)
        .or_else(|| resolve_catalog_option(catalog, field_id, field.value.as_ref()));

    ProjectItemFieldView {
        field_id,
        field_name,
        data_type,
        raw: field.value.clone(),
        text,
    }
}

fn resolve_catalog_option(
    catalog: &ProjectFieldCatalog,
    field_id: Option<u64>,
    value: Option<&Value>,
) -> Option<String> {
    let field_id = field_id?;
    let object = value?.as_object()?;
    let option_id = match object.get("id")? {
        Value::String(value) => value.clone(),
        Value::Number(value) => value.to_string(),
        _ => return None,
    };
    catalog
        .option_name(field_id, &option_id)
        .map(str::to_string)
}

fn unambiguous_field(fields: &[ProjectItemFieldView], name: &str) -> Option<ProjectItemFieldView> {
    let matches: Vec<&ProjectItemFieldView> = fields
        .iter()
        .filter(|field| {
            field
                .field_name
                .as_deref()
                .is_some_and(|field_name| field_name.trim().eq_ignore_ascii_case(name))
        })
        .collect();
    match matches.as_slice() {
        [] => None,
        [only] => Some((*only).clone()),
        many => {
            let first_text = many[0].text.as_deref();
            if many.iter().all(|field| field.text.as_deref() == first_text) {
                Some((*many[0]).clone())
            } else {
                None
            }
        }
    }
}

fn unambiguous_date(fields: &[ProjectItemFieldView]) -> Option<String> {
    let mut dates = HashSet::new();
    for field in fields {
        let Some(name) = field.field_name.as_deref() else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case("date") {
            continue;
        }
        let Some(text) = field.text.as_deref() else {
            continue;
        };
        // An unparseable value means the Date field is unreliable.
        let date = parse_calendar_date(text)?;
        dates.insert(canonical_date(date));
    }
    if dates.len() == 1 {
        dates.into_iter().next()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_api_client::{ProjectV2FieldOption, RichText, SimpleUser};
    use serde_json::json;

    fn sample_project(state: Option<&str>) -> ProjectV2 {
        ProjectV2 {
            id: 300,
            node_id: Some("PVT_1".to_string()),
            owner: Some(SimpleUser {
                login: "acme".to_string(),
                id: 7,
                node_id: None,
                avatar_url: None,
                html_url: None,
                account_type: Some("Organization".to_string()),
                site_admin: None,
            }),
            title: "Roadmap".to_string(),
            number: 2,
            state: state.map(str::to_string),
            ..ProjectV2::default()
        }
    }

    fn priority_field() -> ProjectV2Field {
        ProjectV2Field {
            id: 12345,
            node_id: Some("PVTF_1".to_string()),
            name: "Priority".to_string(),
            data_type: "single_select".to_string(),
            options: vec![ProjectV2FieldOption {
                id: "option_high".to_string(),
                name: RichText::Plain("High".to_string()),
                description: None,
                color: Some("RED".to_string()),
            }],
            ..ProjectV2Field::default()
        }
    }

    #[test]
    fn project_state_unknown_is_not_treated_as_closed() {
        let open = map_project(&sample_project(Some("open")));
        assert_eq!(open.state, ProjectState::Open);
        assert!(!open.hidden_by_default);
        assert_eq!(
            open.url.as_deref(),
            Some("https://github.com/orgs/acme/projects/2")
        );

        let closed = map_project(&sample_project(Some("closed")));
        assert_eq!(closed.state, ProjectState::Closed);
        assert!(closed.hidden_by_default);

        let unknown = map_project(&sample_project(Some("archived_future")));
        assert_eq!(
            unknown.state,
            ProjectState::Unknown("archived_future".to_string())
        );
        assert!(!unknown.hidden_by_default);

        let missing = map_project(&sample_project(None));
        assert_eq!(missing.state, ProjectState::Missing);
        assert!(!missing.hidden_by_default);
    }

    #[test]
    fn fields_catalog_and_item_values_are_mapped_tolerantly() {
        let catalog = ProjectFieldCatalog::from_fields(&[priority_field()]);
        let item = ProjectV2Item {
            id: 13,
            node_id: Some("PVTI_13".to_string()),
            content_type: Some(ProjectV2ContentType::DraftIssue),
            archived_at: Some("2026-12-01T00:00:00Z".to_string()),
            content: Some(json!({"title": "Draft", "__typename": "DraftIssue"})),
            fields: vec![
                ProjectV2ItemFieldValue {
                    id: Some(12345),
                    name: None,
                    data_type: None,
                    value: Some(json!({"name": {"raw": "High"}})),
                },
                ProjectV2ItemFieldValue {
                    id: Some(999),
                    name: Some("Status".to_string()),
                    data_type: Some("single_select".to_string()),
                    value: Some(json!({"name": {"raw": "Done"}})),
                },
            ],
            ..ProjectV2Item::default()
        };
        let mapped = map_project_item(&item, &catalog, Some("PVT_1"), Some("octocat"));
        assert_eq!(mapped.content_type, ProjectItemKind::DraftIssue);
        assert!(mapped.is_archived);
        assert_eq!(mapped.fields[0].field_name.as_deref(), Some("Priority"));
        assert_eq!(mapped.fields[0].data_type.as_deref(), Some("single_select"));
        assert_eq!(
            mapped.status.as_ref().and_then(|s| s.text.as_deref()),
            Some("Done")
        );
        assert_eq!(mapped.priority.level, Some(crate::PriorityLevel::High));
        assert_eq!(mapped.content_title.as_deref(), Some("Draft"));
    }

    #[test]
    fn unknown_and_missing_content_types_stay_neutral() {
        let catalog = ProjectFieldCatalog::default();
        let unknown = ProjectV2Item {
            id: 14,
            content_type: Some(ProjectV2ContentType::Unknown),
            content: Some(json!({"__typename": "FutureThing"})),
            archived_at: None,
            ..ProjectV2Item::default()
        };
        let mapped = map_project_item(&unknown, &catalog, None, None);
        assert_eq!(mapped.content_type, ProjectItemKind::Unknown);
        assert_eq!(mapped.content_type_raw.as_deref(), Some("FutureThing"));
        assert!(!mapped.is_archived);
        assert_eq!(mapped.issue_key(), None);

        let missing = ProjectV2Item {
            id: 15,
            content_type: None,
            content: None,
            ..ProjectV2Item::default()
        };
        let mapped = map_project_item(&missing, &catalog, None, None);
        assert_eq!(mapped.content_type, ProjectItemKind::Missing);
        assert!(!mapped.is_archived);
    }

    #[test]
    fn invalid_archived_at_and_date_suffix_garbage_are_rejected() {
        let catalog = ProjectFieldCatalog::default();
        let item = ProjectV2Item {
            id: 16,
            node_id: Some("PVTI_16".to_string()),
            content_type: Some(ProjectV2ContentType::Issue),
            archived_at: Some("not-a-timestamp".to_string()),
            content: Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
            ..ProjectV2Item::default()
        };
        let mapped = map_project_item(&item, &catalog, None, None);
        assert_eq!(mapped.archived_at, None);
        assert!(!mapped.is_archived);

        let valid = ProjectV2Item {
            archived_at: Some("2026-12-01T00:00:00Z".to_string()),
            ..item.clone()
        };
        let mapped = map_project_item(&valid, &catalog, None, None);
        assert_eq!(mapped.archived_at.as_deref(), Some("2026-12-01T00:00:00Z"));
        assert!(mapped.is_archived);

        let fields = vec![ProjectV2Field {
            id: 3,
            name: "Date".to_string(),
            data_type: "date".to_string(),
            ..ProjectV2Field::default()
        }];
        let with_date = |value: &str| ProjectV2Item {
            id: 17,
            node_id: Some("PVTI_17".to_string()),
            content_type: Some(ProjectV2ContentType::Issue),
            content: Some(json!({"id": 1, "node_id": "I_1", "number": 1, "state": "open"})),
            fields: vec![ProjectV2ItemFieldValue {
                id: Some(3),
                name: None,
                data_type: None,
                value: Some(json!(value)),
            }],
            ..ProjectV2Item::default()
        };
        let garbage = map_project_items(None, &[with_date("2027-01-10garbage")], &fields, None);
        assert_eq!(garbage[0].due_date, None);
        let valid_date = map_project_items(None, &[with_date("2027-01-10")], &fields, None);
        assert_eq!(valid_date[0].due_date.as_deref(), Some("2027-01-10"));
    }

    #[test]
    fn embedded_project_pr_without_reviewer_data_is_no_data() {
        let catalog = ProjectFieldCatalog::default();
        let item = ProjectV2Item {
            id: 18,
            node_id: Some("PVTI_18".to_string()),
            content_type: Some(ProjectV2ContentType::PullRequest),
            content: Some(json!({
                "id": 7,
                "node_id": "PR_7",
                "number": 7,
                "title": "Embedded PR",
                "state": "open",
                "draft": false,
                "user": {"login": "octocat", "id": 1}
            })),
            ..ProjectV2Item::default()
        };
        let mapped = map_project_item(&item, &catalog, Some("PVT_1"), Some("reviewer"));
        let pr = mapped.embedded_pull_request.as_ref().expect("embedded PR");
        assert_eq!(pr.requested_reviewers_state, crate::DataState::NoData);
        assert_eq!(pr.viewer_review_requested, None);
        assert_eq!(pr.attention, crate::AttentionState::NoData);
        assert_eq!(pr.involves_viewer(), None);
    }
}

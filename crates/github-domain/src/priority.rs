use github_api_client::IssueFieldValue;
use serde::{Deserialize, Serialize};

use crate::common::{non_empty, value_text};
use crate::project::ProjectItemFieldView;

/// Recognized reliable priority levels from GitHub Priority fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorityLevel {
    /// `Urgent` or `High`.
    High,
    /// `Medium`.
    Medium,
    /// `Low`.
    Low,
}

impl PriorityLevel {
    /// Sort rank: High, Medium, Low; unknown priorities go after known ones.
    pub fn sort_rank(self) -> u8 {
        match self {
            Self::High => 0,
            Self::Medium => 1,
            Self::Low => 2,
        }
    }
}

/// Why a priority is or is not reliable for display/sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PriorityState {
    /// A single recognized level was derived.
    Known,
    /// Priority field exists but the value is not recognized.
    Unknown,
    /// Conflicting priority values/fields; must not be guessed.
    Ambiguous,
    /// No Priority field/value available.
    Missing,
}

/// Priority mapping preserving raw values and never treating unknown as low
/// or completed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PriorityMapping {
    /// Recognized priority level, only when unambiguous.
    pub level: Option<PriorityLevel>,
    /// Mapping state.
    pub state: PriorityState,
    /// Original non-empty priority values in source order.
    pub raw_values: Vec<String>,
}

impl PriorityMapping {
    /// Missing priority.
    pub fn missing() -> Self {
        Self {
            level: None,
            state: PriorityState::Missing,
            raw_values: Vec::new(),
        }
    }

    /// True only for an unambiguous recognized value.
    pub fn is_known(&self) -> bool {
        self.state == PriorityState::Known && self.level.is_some()
    }

    /// Rank used by task sorting; unknown/missing/ambiguous sort last.
    pub fn sort_rank(&self) -> u8 {
        self.level.map(PriorityLevel::sort_rank).unwrap_or(3)
    }
}

/// True only for the documented `Priority` field (renamed fields are ignored).
pub fn is_priority_field_name(name: &str) -> bool {
    name.trim().eq_ignore_ascii_case("priority")
}

/// Parse a documented priority option value.
///
/// Recognized: `Urgent`/`High` -> high, `Medium` -> medium, `Low` -> low.
/// Anything else is not guessed.
pub fn parse_priority_value(raw: &str) -> Option<PriorityLevel> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "urgent" | "high" => Some(PriorityLevel::High),
        "medium" => Some(PriorityLevel::Medium),
        "low" => Some(PriorityLevel::Low),
        _ => None,
    }
}

fn build_priority(raw_values: Vec<String>) -> PriorityMapping {
    if raw_values.is_empty() {
        return PriorityMapping::missing();
    }
    let parsed: Vec<Option<PriorityLevel>> = raw_values
        .iter()
        .map(|raw| parse_priority_value(raw))
        .collect();
    let mut levels: Vec<PriorityLevel> = parsed.iter().flatten().copied().collect();
    levels.sort_by_key(|level| level.sort_rank());
    levels.dedup();
    let unknown_count = parsed.iter().filter(|level| level.is_none()).count();

    if levels.is_empty() {
        return PriorityMapping {
            level: None,
            state: PriorityState::Unknown,
            raw_values,
        };
    }
    if levels.len() > 1 || unknown_count > 0 {
        return PriorityMapping {
            level: None,
            state: PriorityState::Ambiguous,
            raw_values,
        };
    }
    PriorityMapping {
        level: levels.first().copied(),
        state: PriorityState::Known,
        raw_values,
    }
}

/// Map Priority from `Issue.issue_field_values` (no `/issue-fields`
/// definitions endpoint is used).
pub fn priority_from_issue_fields(values: &[IssueFieldValue]) -> PriorityMapping {
    let mut raw_values = Vec::new();
    for value in values {
        let Some(name) = non_empty(value.issue_field_name.as_deref()) else {
            continue;
        };
        if !is_priority_field_name(&name) {
            continue;
        }
        if let Some(data_type) = non_empty(value.data_type.as_deref()) {
            if !data_type.eq_ignore_ascii_case("single_select") {
                continue;
            }
        }
        let raw = value
            .single_select_option
            .as_ref()
            .and_then(|option| non_empty(option.name.as_deref()))
            .or_else(|| value.value.as_ref().and_then(value_text));
        if let Some(raw) = raw {
            raw_values.push(raw);
        }
    }
    build_priority(raw_values)
}

/// Map Priority from mapped Projects v2 item fields (`fields[]`).
pub fn priority_from_project_fields(fields: &[ProjectItemFieldView]) -> PriorityMapping {
    let mut raw_values = Vec::new();
    for field in fields {
        let Some(name) = non_empty(field.field_name.as_deref()) else {
            continue;
        };
        if !is_priority_field_name(&name) {
            continue;
        }
        if let Some(data_type) = non_empty(field.data_type.as_deref()) {
            if !data_type.eq_ignore_ascii_case("single_select") {
                continue;
            }
        }
        let raw =
            non_empty(field.text.as_deref()).or_else(|| field.raw.as_ref().and_then(value_text));
        if let Some(raw) = raw {
            raw_values.push(raw);
        }
    }
    build_priority(raw_values)
}

/// Merge priority sources (issue fields and project fields) conservatively.
///
/// Missing sources are ignored; any ambiguity or unknown value next to a
/// recognized one neutralizes the result instead of guessing.
pub fn merge_priorities(parts: &[&PriorityMapping]) -> PriorityMapping {
    let present: Vec<&PriorityMapping> = parts
        .iter()
        .copied()
        .filter(|part| part.state != PriorityState::Missing)
        .collect();
    if present.is_empty() {
        return PriorityMapping::missing();
    }

    let mut raw_values = Vec::new();
    for part in &present {
        raw_values.extend(part.raw_values.iter().cloned());
    }

    if present
        .iter()
        .any(|part| part.state == PriorityState::Ambiguous)
    {
        return PriorityMapping {
            level: None,
            state: PriorityState::Ambiguous,
            raw_values,
        };
    }

    let mut levels: Vec<PriorityLevel> = present.iter().filter_map(|part| part.level).collect();
    levels.sort_by_key(|level| level.sort_rank());
    levels.dedup();
    let has_unknown = present
        .iter()
        .any(|part| part.state == PriorityState::Unknown);

    if levels.is_empty() {
        return PriorityMapping {
            level: None,
            state: PriorityState::Unknown,
            raw_values,
        };
    }
    if levels.len() > 1 || has_unknown {
        return PriorityMapping {
            level: None,
            state: PriorityState::Ambiguous,
            raw_values,
        };
    }

    PriorityMapping {
        level: levels.first().copied(),
        state: PriorityState::Known,
        raw_values,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use github_api_client::IssueFieldOption;
    use serde_json::json;

    fn issue_field(
        name: &str,
        option: Option<&str>,
        value: Option<serde_json::Value>,
    ) -> IssueFieldValue {
        IssueFieldValue {
            issue_field_id: Some(1),
            issue_field_name: Some(name.to_string()),
            data_type: Some("single_select".to_string()),
            value,
            single_select_option: option.map(|name| IssueFieldOption {
                id: Some(2),
                name: Some(name.to_string()),
                color: None,
            }),
            ..IssueFieldValue::default()
        }
    }

    #[test]
    fn documented_values_map_case_insensitively() {
        assert_eq!(parse_priority_value("Urgent"), Some(PriorityLevel::High));
        assert_eq!(parse_priority_value("High"), Some(PriorityLevel::High));
        assert_eq!(
            parse_priority_value(" Medium "),
            Some(PriorityLevel::Medium)
        );
        assert_eq!(parse_priority_value("low"), Some(PriorityLevel::Low));
        assert_eq!(parse_priority_value("Critical"), None);
    }

    #[test]
    fn unknown_and_conflicting_values_are_not_guessed() {
        let unknown =
            priority_from_issue_fields(&[issue_field("Priority", Some("Critical"), None)]);
        assert_eq!(unknown.state, PriorityState::Unknown);
        assert_eq!(unknown.level, None);
        assert_eq!(unknown.sort_rank(), 3);

        let conflicting = priority_from_issue_fields(&[
            issue_field("Priority", Some("High"), None),
            issue_field("Priority", Some("Low"), None),
        ]);
        assert_eq!(conflicting.state, PriorityState::Ambiguous);
        assert_eq!(conflicting.level, None);
        assert_eq!(conflicting.raw_values, vec!["High", "Low"]);
    }

    #[test]
    fn renamed_fields_are_ignored() {
        let mapping = priority_from_issue_fields(&[issue_field("Severity", Some("High"), None)]);
        assert_eq!(mapping.state, PriorityState::Missing);
        assert!(!mapping.is_known());
    }

    #[test]
    fn issue_value_shapes_are_tolerated() {
        let mapping = priority_from_issue_fields(&[issue_field(
            "Priority",
            None,
            Some(json!({"name": {"raw": "High"}})),
        )]);
        assert_eq!(mapping.level, Some(PriorityLevel::High));
        assert_eq!(mapping.state, PriorityState::Known);
    }

    #[test]
    fn merging_known_and_unknown_is_ambiguous() {
        let known = priority_from_issue_fields(&[issue_field("Priority", Some("Medium"), None)]);
        let unknown = priority_from_issue_fields(&[issue_field("Priority", Some("TBD"), None)]);
        let merged = merge_priorities(&[&known, &unknown]);
        assert_eq!(merged.state, PriorityState::Ambiguous);
        assert_eq!(merged.level, None);

        let merged_missing = merge_priorities(&[&PriorityMapping::missing(), &known]);
        assert!(merged_missing.is_known());
        assert_eq!(merged_missing.level, Some(PriorityLevel::Medium));
    }
}

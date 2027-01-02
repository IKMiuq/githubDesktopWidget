use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime};

/// Fixed MVP freshness threshold: strictly less than 24 elapsed hours.
pub const NEW_THRESHOLD_HOURS: u64 = 24;
/// Fixed MVP inactivity threshold: strictly more than 72 elapsed hours.
pub const INACTIVE_THRESHOLD_HOURS: u64 = 72;

const NEW_THRESHOLD: Duration = Duration::from_secs(NEW_THRESHOLD_HOURS * 60 * 60);
const INACTIVE_THRESHOLD: Duration = Duration::from_secs(INACTIVE_THRESHOLD_HOURS * 60 * 60);

/// Availability of mapped data without substituting zero/fake values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DataState {
    /// Data is present and complete for the mapped scope.
    Available,
    /// Some data is usable, but part of the scope is missing/restricted.
    Partial,
    /// No usable data; UI renders the localizable "No data" state.
    NoData,
    /// Source is unavailable (permission/error/not fetched).
    Unavailable,
}

/// Freshness flags computed from reliable UTC instants.
///
/// `None` means the corresponding timestamp is missing/invalid and the UI
/// must show a neutral/`No data` state instead of guessing "new" or "inactive".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Freshness {
    /// Strictly less than 24 elapsed hours since creation.
    pub is_new: Option<bool>,
    /// Strictly more than 72 elapsed hours since last reliable activity.
    pub is_inactive: Option<bool>,
}

/// Account owner type preserved with its raw API value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountType {
    /// Raw API `type` string, when present.
    pub raw: Option<String>,
    /// Classified account type.
    pub kind: AccountTypeKind,
}

/// Known/unknown classification of the GitHub account type.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountTypeKind {
    /// `User`.
    User,
    /// `Organization`.
    Organization,
    /// Recognized as present but not one of the mapped values.
    Unknown,
    /// Field was absent/null/empty.
    Missing,
}

impl AccountType {
    /// Map a raw API account type without discarding unknown values.
    pub fn from_raw(raw: Option<&str>) -> Self {
        let raw = non_empty(raw);
        let kind = match raw.as_deref() {
            Some(value) if value.eq_ignore_ascii_case("user") => AccountTypeKind::User,
            Some(value) if value.eq_ignore_ascii_case("organization") => {
                AccountTypeKind::Organization
            }
            Some(_) => AccountTypeKind::Unknown,
            None => AccountTypeKind::Missing,
        };
        Self { raw, kind }
    }
}

/// Parse an RFC 3339 timestamp into a UTC instant.
///
/// Invalid or empty values return `None`; offsets are normalized to UTC.
pub fn parse_timestamp(value: Option<&str>) -> Option<SystemTime> {
    let value = value?.trim();
    if value.is_empty() {
        return None;
    }
    github_api_client::parse_rfc3339(value)
}

/// Pick the latest parseable timestamp and preserve its original string.
pub fn max_timestamp(values: &[Option<&str>]) -> Option<String> {
    let mut best: Option<(SystemTime, String)> = None;
    for value in values.iter().flatten() {
        let Some(trimmed) = non_empty(Some(value)) else {
            continue;
        };
        let Some(parsed) = parse_timestamp(Some(&trimmed)) else {
            continue;
        };
        let replace = match &best {
            Some((current, _)) => parsed > *current,
            None => true,
        };
        if replace {
            best = Some((parsed, trimmed));
        }
    }
    best.map(|(_, value)| value)
}

/// Accept a non-empty RFC 3339 timestamp; invalid values are rejected.
pub(crate) fn valid_timestamp(value: Option<&str>) -> Option<String> {
    let value = non_empty(value)?;
    parse_timestamp(Some(&value)).map(|_| value)
}

/// Evaluate the 24 h/72 h thresholds using actually elapsed UTC time.
///
/// Boundaries follow PRD AC-TASKUI-3:
/// - `created_at` exactly 24 h ago is not new;
/// - `last_activity_at` exactly 72 h ago is not inactive;
/// - 72 h 01 min ago is inactive;
/// - missing/invalid/future timestamps yield `None` (no false "inactive").
pub fn evaluate_freshness(
    created_at: Option<&str>,
    last_activity_at: Option<&str>,
    now: SystemTime,
) -> Freshness {
    let is_new = elapsed_since(created_at, now).map(|elapsed| elapsed < NEW_THRESHOLD);
    let is_inactive =
        elapsed_since(last_activity_at, now).map(|elapsed| elapsed > INACTIVE_THRESHOLD);
    Freshness {
        is_new,
        is_inactive,
    }
}

fn elapsed_since(value: Option<&str>, now: SystemTime) -> Option<Duration> {
    let timestamp = parse_timestamp(value)?;
    now.duration_since(timestamp).ok()
}

/// Parse a `YYYY-MM-DD` calendar date (optionally followed by a time suffix).
///
/// Used for reliable project Date fields and milestone due dates. A suffix is
/// accepted only when it forms a valid RFC 3339 time (for example
/// `2027-01-10T00:00:00Z`); trailing garbage is rejected.
pub fn parse_calendar_date(value: &str) -> Option<Date> {
    let value = value.trim();
    if value.len() < 10 {
        return None;
    }
    let date_part = value.get(..10)?;
    let bytes = date_part.as_bytes();
    if bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let year = parse_digits(value.get(0..4)?)?;
    let month = parse_digits(value.get(5..7)?)?;
    let day = parse_digits(value.get(8..10)?)?;
    let month = Month::try_from(u8::try_from(month).ok()?).ok()?;
    let day = u8::try_from(day).ok()?;
    let date = Date::from_calendar_date(year, month, day).ok()?;
    let suffix = value.get(10..)?;
    if suffix.is_empty() {
        return Some(date);
    }
    if !suffix.starts_with('T') && !suffix.starts_with('t') {
        return None;
    }
    let parsed = OffsetDateTime::parse(value, &Rfc3339).ok()?;
    if parsed.date() == date {
        Some(date)
    } else {
        None
    }
}

fn parse_digits(value: &str) -> Option<i32> {
    if value.is_empty() || !value.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    value.parse().ok()
}

/// Utility returning a trimmed non-empty owned string.
pub(crate) fn non_empty(value: Option<&str>) -> Option<String> {
    let value = value?.trim();
    if value.is_empty() {
        None
    } else {
        Some(value.to_string())
    }
}

/// Convert a timestamp to the UTC calendar date, if it is after the epoch.
pub(crate) fn utc_date(now: SystemTime) -> Option<Date> {
    let seconds = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
    let seconds = i64::try_from(seconds).ok()?;
    OffsetDateTime::from_unix_timestamp(seconds)
        .ok()
        .map(|instant| instant.date())
}

/// Canonical `YYYY-MM-DD` string for a valid `time::Date`.
pub(crate) fn canonical_date(date: Date) -> String {
    let month = u8::from(date.month());
    format!("{:04}-{month:02}-{:02}", date.year(), date.day())
}

/// Compare a list of logins with the viewer login (case-insensitive).
///
/// Returns `None` when the viewer login is unknown. An empty list with a
/// known viewer yields `Some(false)`.
pub fn contains_login(logins: &[String], viewer_login: Option<&str>) -> Option<bool> {
    let viewer = viewer_login?.trim();
    if viewer.is_empty() {
        return None;
    }
    Some(
        logins
            .iter()
            .any(|login| login.eq_ignore_ascii_case(viewer)),
    )
}

/// Extract a display text from tolerant GitHub field value shapes.
///
/// Handles plain strings, `{raw, html}`, `single_select_option.name` and
/// `{name: {raw, html}}` / `{name: "High"}` without guessing unknown shapes.
pub(crate) fn value_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => non_empty(Some(text)),
        Value::Object(map) => {
            if let Some(text) = map.get("name").and_then(value_text) {
                return Some(text);
            }
            if let Some(text) = map.get("single_select_option").and_then(value_text) {
                return Some(text);
            }
            if let Some(Value::String(raw)) = map.get("raw") {
                return non_empty(Some(raw));
            }
            None
        }
        _ => None,
    }
}

/// Extract a nested string field from a JSON object path.
pub(crate) fn json_str<'a>(value: &'a Value, path: &[&str]) -> Option<&'a str> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_str()
}

/// Extract a nested u64 field from a JSON object path.
pub(crate) fn json_u64(value: &Value, path: &[&str]) -> Option<u64> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_u64()
}

/// Extract a nested bool field from a JSON object path.
pub(crate) fn json_bool(value: &Value, path: &[&str]) -> Option<bool> {
    let mut current = value;
    for key in path {
        current = current.get(*key)?;
    }
    current.as_bool()
}

/// Stable entity identity: prefer the GitHub node id, then numeric id, then
/// repository+number, then a deterministic composite.
pub(crate) fn stable_identity(
    node_id: Option<&str>,
    numeric_id: u64,
    repository_url: Option<&str>,
    number: u64,
    title: &str,
) -> String {
    if let Some(node_id) = non_empty(node_id) {
        return node_id;
    }
    if numeric_id > 0 {
        return format!("id:{numeric_id}");
    }
    if let (Some(repository_url), true) = (non_empty(repository_url), number > 0) {
        return format!("{repository_url}#{number}");
    }
    format!("title:{}#{number}", title.trim())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::UNIX_EPOCH;

    fn instant(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(seconds)
    }

    #[test]
    fn freshness_boundaries_follow_elapsed_utc_hours() {
        let now = instant(1_800_000_000);
        let created_23h59 = "2027-01-14T08:01:00Z";
        let created_24h00 = "2027-01-14T08:00:00Z";
        let created_23h59_offset = "2027-01-14T11:01:00+03:00";

        assert_eq!(
            evaluate_freshness(Some(created_23h59), None, now).is_new,
            Some(true)
        );
        assert_eq!(
            evaluate_freshness(Some(created_24h00), None, now).is_new,
            Some(false)
        );
        assert_eq!(
            evaluate_freshness(Some(created_23h59_offset), None, now).is_new,
            Some(true)
        );

        let activity_71h59 = "2027-01-12T08:01:00Z";
        let activity_72h00 = "2027-01-12T08:00:00Z";
        let activity_72h01 = "2027-01-12T07:59:00Z";

        assert_eq!(
            evaluate_freshness(None, Some(activity_71h59), now).is_inactive,
            Some(false)
        );
        assert_eq!(
            evaluate_freshness(None, Some(activity_72h00), now).is_inactive,
            Some(false)
        );
        assert_eq!(
            evaluate_freshness(None, Some(activity_72h01), now).is_inactive,
            Some(true)
        );
    }

    #[test]
    fn missing_or_invalid_or_future_timestamps_stay_neutral() {
        let now = instant(1_800_000_000);
        assert_eq!(evaluate_freshness(None, None, now).is_new, None);
        assert_eq!(
            evaluate_freshness(Some("not-a-date"), Some("2027-13-40T99:00:00Z"), now).is_inactive,
            None
        );
        assert_eq!(
            evaluate_freshness(
                Some("2028-01-01T00:00:00Z"),
                Some("2028-01-01T00:00:00Z"),
                now
            )
            .is_inactive,
            None
        );
    }

    #[test]
    fn calendar_dates_are_strict() {
        assert!(parse_calendar_date("2027-01-10").is_some());
        assert!(parse_calendar_date("2027-01-10T12:00:00Z").is_some());
        assert!(parse_calendar_date("2027-01-10T12:00:00+03:00").is_some());
        assert!(parse_calendar_date("2027-02-30").is_none());
        assert!(parse_calendar_date("2027-1-1").is_none());
        assert!(parse_calendar_date("").is_none());
        assert!(parse_calendar_date("2027-01-10garbage").is_none());
        assert!(parse_calendar_date("2027-01-10T12:00:00Zgarbage").is_none());
        assert!(parse_calendar_date("2027-01-10T25:00:00Z").is_none());
        assert!(parse_calendar_date("2027-01-10 12:00:00Z").is_none());
    }

    #[test]
    fn unknown_account_types_are_preserved() {
        let account_type = AccountType::from_raw(Some("EnterpriseUser"));
        assert_eq!(account_type.raw.as_deref(), Some("EnterpriseUser"));
        assert_eq!(account_type.kind, AccountTypeKind::Unknown);
        assert_eq!(AccountType::from_raw(None).kind, AccountTypeKind::Missing);
    }
}

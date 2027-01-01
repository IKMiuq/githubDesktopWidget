use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const CURRENT_CONFIG_VERSION: u32 = 1;
pub const DEFAULT_REFRESH_INTERVAL_SECS: u64 = 60;
pub const MIN_REFRESH_INTERVAL_SECS: u64 = 10;
pub const MAX_REFRESH_INTERVAL_SECS: u64 = 24 * 60 * 60;
pub const DEFAULT_OPACITY: f64 = 1.0;
pub const DEFAULT_SCALE: f64 = 1.0;
pub const MIN_SCALE: f64 = 0.5;
pub const MAX_SCALE: f64 = 2.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Language {
    #[default]
    En,
    Ru,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RefreshIntervals {
    pub activity: u64,
    pub tasks: u64,
    pub repositories: u64,
    pub notifications: u64,
}

impl Default for RefreshIntervals {
    fn default() -> Self {
        Self {
            activity: DEFAULT_REFRESH_INTERVAL_SECS,
            tasks: DEFAULT_REFRESH_INTERVAL_SECS,
            repositories: DEFAULT_REFRESH_INTERVAL_SECS,
            notifications: DEFAULT_REFRESH_INTERVAL_SECS,
        }
    }
}

impl RefreshIntervals {
    fn normalize(&mut self) {
        for value in [
            &mut self.activity,
            &mut self.tasks,
            &mut self.repositories,
            &mut self.notifications,
        ] {
            *value = (*value).clamp(MIN_REFRESH_INTERVAL_SECS, MAX_REFRESH_INTERVAL_SECS);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct NotificationCategories {
    pub mentions: bool,
    pub assignments: bool,
    #[serde(alias = "review_requests")]
    pub review_requests: bool,
}

impl Default for NotificationCategories {
    fn default() -> Self {
        Self {
            mentions: true,
            assignments: true,
            review_requests: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppConfig {
    pub version: u32,
    pub theme: Theme,
    pub language: Language,
    #[serde(alias = "refresh_intervals", alias = "intervals")]
    pub refresh_intervals: RefreshIntervals,
    pub opacity: f64,
    pub scale: f64,
    pub autostart: bool,
    #[serde(alias = "notification_categories")]
    pub notification_categories: NotificationCategories,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            version: CURRENT_CONFIG_VERSION,
            theme: Theme::default(),
            language: Language::default(),
            refresh_intervals: RefreshIntervals::default(),
            opacity: DEFAULT_OPACITY,
            scale: DEFAULT_SCALE,
            autostart: false,
            notification_categories: NotificationCategories::default(),
        }
    }
}

impl AppConfig {
    pub fn normalized(mut self) -> Self {
        self.version = CURRENT_CONFIG_VERSION;
        self.refresh_intervals.normalize();
        self.opacity = if self.opacity.is_finite() {
            self.opacity.clamp(0.0, 1.0)
        } else {
            DEFAULT_OPACITY
        };
        self.scale = if self.scale.is_finite() {
            self.scale.clamp(MIN_SCALE, MAX_SCALE)
        } else {
            DEFAULT_SCALE
        };
        self
    }
}

pub(crate) fn parse_config(raw: &str) -> AppConfig {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => parse_config_value(value),
        Err(_) => AppConfig::default(),
    }
}

pub(crate) fn parse_config_value(value: Value) -> AppConfig {
    let version = value.get("version").cloned();
    let migrated = match version {
        None => Some(migrate_v0_to_v1(value)),
        Some(version) => match version.as_u64() {
            Some(0) => Some(migrate_v0_to_v1(value)),
            Some(version) if version == u64::from(CURRENT_CONFIG_VERSION) => Some(value),
            _ => None,
        },
    };

    let Some(migrated) = migrated else {
        return AppConfig::default();
    };

    serde_json::from_value::<AppConfig>(migrated)
        .map(AppConfig::normalized)
        .unwrap_or_default()
}

fn first_present<'a>(map: &'a Map<String, Value>, keys: &[&str]) -> Option<&'a Value> {
    keys.iter().find_map(|key| map.get(*key))
}

fn migrate_v0_to_v1(value: Value) -> Value {
    let Some(legacy) = value.as_object() else {
        return Value::Object(Map::new());
    };

    let mut out = Map::new();
    out.insert("version".to_string(), json!(CURRENT_CONFIG_VERSION));

    for key in ["theme", "language", "scale"] {
        if let Some(value) = legacy.get(key) {
            out.insert(key.to_string(), value.clone());
        }
    }

    if let Some(value) = first_present(legacy, &["autostart", "autoStart"]) {
        out.insert("autostart".to_string(), value.clone());
    }

    if let Some(opacity) = legacy.get("opacity") {
        out.insert("opacity".to_string(), opacity.clone());
    } else if let Some(transparency) = legacy.get("transparency").and_then(Value::as_f64) {
        out.insert(
            "opacity".to_string(),
            json!((1.0 - transparency).clamp(0.0, 1.0)),
        );
    }

    let mut intervals = Map::new();
    if let Some(source) = first_present(
        legacy,
        &["refreshIntervals", "refresh_intervals", "intervals"],
    )
    .and_then(Value::as_object)
    {
        for key in ["activity", "tasks", "repositories", "notifications"] {
            if let Some(value) = source.get(key) {
                intervals.insert(key.to_string(), value.clone());
            }
        }
    }
    if let Some(interval) = first_present(legacy, &["refreshInterval", "refresh_interval"]) {
        for key in ["activity", "tasks", "repositories", "notifications"] {
            intervals
                .entry(key.to_string())
                .or_insert_with(|| interval.clone());
        }
    }
    if !intervals.is_empty() {
        out.insert("refreshIntervals".to_string(), Value::Object(intervals));
    }

    let mut categories = Map::new();
    if let Some(source) = first_present(
        legacy,
        &["notificationCategories", "notification_categories"],
    )
    .and_then(Value::as_object)
    {
        for (source_key, target_key) in [
            ("mentions", "mentions"),
            ("assignments", "assignments"),
            ("reviewRequests", "reviewRequests"),
            ("review_requests", "reviewRequests"),
        ] {
            if let Some(value) = source.get(source_key) {
                categories
                    .entry(target_key.to_string())
                    .or_insert_with(|| value.clone());
            }
        }
    }
    if !categories.is_empty() {
        out.insert(
            "notificationCategories".to_string(),
            Value::Object(categories),
        );
    }

    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_versioned_and_safe() {
        let config = AppConfig::default();

        assert_eq!(config.version, CURRENT_CONFIG_VERSION);
        assert_eq!(config.theme, Theme::System);
        assert_eq!(config.language, Language::En);
        assert_eq!(
            config.refresh_intervals,
            RefreshIntervals {
                activity: 60,
                tasks: 60,
                repositories: 60,
                notifications: 60,
            }
        );
        assert_eq!(config.opacity, 1.0);
        assert_eq!(config.scale, 1.0);
        assert!(!config.autostart);
        assert_eq!(
            config.notification_categories,
            NotificationCategories {
                mentions: true,
                assignments: true,
                review_requests: true,
            }
        );
    }

    #[test]
    fn serializes_with_camel_case_fields_and_no_secret_fields() {
        let value = serde_json::to_value(AppConfig::default()).unwrap();

        assert_eq!(value["version"], json!(1));
        assert_eq!(value["theme"], json!("system"));
        assert_eq!(value["language"], json!("en"));
        assert_eq!(value["refreshIntervals"]["activity"], json!(60));
        assert_eq!(value["opacity"], json!(1.0));
        assert_eq!(value["scale"], json!(1.0));
        assert_eq!(value["autostart"], json!(false));
        assert_eq!(value["notificationCategories"]["mentions"], json!(true));
        assert_eq!(
            value["notificationCategories"]["reviewRequests"],
            json!(true)
        );
        let serialized = value.to_string();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("secret"));
    }

    #[test]
    fn partial_v1_config_uses_defaults_for_missing_fields() {
        let config = parse_config(r#"{"version":1,"theme":"dark"}"#);

        assert_eq!(config.version, CURRENT_CONFIG_VERSION);
        assert_eq!(config.theme, Theme::Dark);
        assert_eq!(config.language, Language::En);
        assert_eq!(
            config.refresh_intervals.activity,
            DEFAULT_REFRESH_INTERVAL_SECS
        );
        assert_eq!(config.opacity, DEFAULT_OPACITY);
        assert_eq!(config.scale, DEFAULT_SCALE);
        assert!(!config.autostart);
        assert!(config.notification_categories.review_requests);
    }

    #[test]
    fn migrates_unversioned_legacy_config_and_drops_tokens() {
        let raw = r#"{
            "theme": "dark",
            "language": "ru",
            "refreshInterval": 120,
            "opacity": 0.7,
            "scale": 1.25,
            "autostart": true,
            "notificationCategories": {
                "mentions": false,
                "assignments": true,
                "review_requests": false
            },
            "token": "ghp_legacy_secret"
        }"#;

        let config = parse_config(raw);

        assert_eq!(config.version, CURRENT_CONFIG_VERSION);
        assert_eq!(config.theme, Theme::Dark);
        assert_eq!(config.language, Language::Ru);
        assert_eq!(config.refresh_intervals.activity, 120);
        assert_eq!(config.refresh_intervals.tasks, 120);
        assert_eq!(config.refresh_intervals.repositories, 120);
        assert_eq!(config.refresh_intervals.notifications, 120);
        assert_eq!(config.opacity, 0.7);
        assert_eq!(config.scale, 1.25);
        assert!(config.autostart);
        assert!(!config.notification_categories.mentions);
        assert!(config.notification_categories.assignments);
        assert!(!config.notification_categories.review_requests);

        let serialized = serde_json::to_string(&config).unwrap();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("ghp_legacy_secret"));
    }

    #[test]
    fn migrates_version_zero_and_legacy_aliases() {
        let config = parse_config_value(json!({
            "version": 0,
            "transparency": 0.25,
            "autoStart": true,
            "refresh_intervals": {"tasks": 45},
            "notification_categories": {"reviewRequests": false}
        }));

        assert_eq!(config.version, CURRENT_CONFIG_VERSION);
        assert!((config.opacity - 0.75).abs() < f64::EPSILON);
        assert!(config.autostart);
        assert_eq!(config.refresh_intervals.tasks, 45);
        assert_eq!(
            config.refresh_intervals.activity,
            DEFAULT_REFRESH_INTERVAL_SECS
        );
        assert!(!config.notification_categories.review_requests);
    }

    #[test]
    fn invalid_and_unsupported_configs_fall_back_to_defaults() {
        assert_eq!(parse_config("{ not json"), AppConfig::default());
        assert_eq!(parse_config("[]"), AppConfig::default());
        assert_eq!(
            parse_config_value(json!({"version": 1, "theme": "neon"})),
            AppConfig::default()
        );
        assert_eq!(
            parse_config_value(json!({"version": 99, "theme": "dark"})),
            AppConfig::default()
        );
        assert_eq!(
            parse_config_value(json!({"version": "1", "theme": "dark"})),
            AppConfig::default()
        );
    }

    #[test]
    fn out_of_range_values_are_normalized() {
        let config = parse_config_value(json!({
            "version": 1,
            "opacity": 4.0,
            "scale": 0.1,
            "refreshIntervals": {"activity": 1}
        }));

        assert_eq!(config.opacity, 1.0);
        assert_eq!(config.scale, MIN_SCALE);
        assert_eq!(config.refresh_intervals.activity, MIN_REFRESH_INTERVAL_SECS);
        assert_eq!(
            config.refresh_intervals.tasks,
            DEFAULT_REFRESH_INTERVAL_SECS
        );
    }

    #[test]
    fn token_fields_in_v1_files_are_ignored_and_never_serialized() {
        let raw = r#"{
            "version": 1,
            "theme": "dark",
            "token": "ghp_secret",
            "accessToken": "ghp_secret_2"
        }"#;

        let config = parse_config(raw);
        assert_eq!(config.theme, Theme::Dark);

        let serialized = serde_json::to_string(&config.normalized()).unwrap();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("secret"));
    }
}

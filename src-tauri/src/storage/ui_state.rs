use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

pub const CURRENT_UI_STATE_VERSION: u32 = 1;
pub const DEFAULT_WINDOW_WIDTH: f64 = 420.0;
pub const DEFAULT_WINDOW_HEIGHT: f64 = 640.0;
pub const MIN_WINDOW_WIDTH: f64 = 360.0;
pub const MIN_WINDOW_HEIGHT: f64 = 480.0;
pub const MAX_WINDOW_DIMENSION: f64 = 10000.0;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabId {
    #[default]
    Activity,
    Tasks,
    Profile,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortField {
    Title,
    Created,
    #[default]
    Updated,
    DueDate,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SortDirection {
    Asc,
    #[default]
    Desc,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SortPreference {
    pub field: SortField,
    pub direction: SortDirection,
}

impl Default for SortPreference {
    fn default() -> Self {
        Self {
            field: SortField::Updated,
            direction: SortDirection::Desc,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct WindowGeometry {
    pub x: Option<f64>,
    pub y: Option<f64>,
    pub width: f64,
    pub height: f64,
}

impl Default for WindowGeometry {
    fn default() -> Self {
        Self {
            x: None,
            y: None,
            width: DEFAULT_WINDOW_WIDTH,
            height: DEFAULT_WINDOW_HEIGHT,
        }
    }
}

impl WindowGeometry {
    pub fn normalized(mut self) -> Self {
        if self.x.is_some_and(|value| !value.is_finite()) {
            self.x = None;
        }
        if self.y.is_some_and(|value| !value.is_finite()) {
            self.y = None;
        }
        self.width = normalize_dimension(self.width, DEFAULT_WINDOW_WIDTH, MIN_WINDOW_WIDTH);
        self.height = normalize_dimension(self.height, DEFAULT_WINDOW_HEIGHT, MIN_WINDOW_HEIGHT);
        self
    }
}

fn normalize_dimension(value: f64, default: f64, minimum: f64) -> f64 {
    if !value.is_finite() || value <= 0.0 {
        default
    } else {
        value.clamp(minimum, MAX_WINDOW_DIMENSION)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UiState {
    pub version: u32,
    pub window: WindowGeometry,
    #[serde(alias = "selected_tab")]
    pub selected_tab: TabId,
    #[serde(alias = "expanded_projects")]
    pub expanded_projects: Vec<String>,
    pub sort: SortPreference,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            version: CURRENT_UI_STATE_VERSION,
            window: WindowGeometry::default(),
            selected_tab: TabId::default(),
            expanded_projects: Vec::new(),
            sort: SortPreference::default(),
        }
    }
}

impl UiState {
    pub fn normalized(mut self) -> Self {
        self.version = CURRENT_UI_STATE_VERSION;
        self.window = self.window.normalized();

        let mut seen = HashSet::new();
        let mut expanded = Vec::with_capacity(self.expanded_projects.len());
        for project in self.expanded_projects {
            let project = project.trim().to_string();
            if !project.is_empty() && seen.insert(project.clone()) {
                expanded.push(project);
            }
        }
        self.expanded_projects = expanded;
        self
    }
}

pub(crate) fn parse_ui_state(raw: &str) -> UiState {
    match serde_json::from_str::<Value>(raw) {
        Ok(value) => parse_ui_state_value(value),
        Err(_) => UiState::default(),
    }
}

pub(crate) fn parse_ui_state_value(value: Value) -> UiState {
    let version = value.get("version").cloned();
    let migrated = match version {
        None => Some(migrate_v0_to_v1(value)),
        Some(version) => match version.as_u64() {
            Some(0) => Some(migrate_v0_to_v1(value)),
            Some(version) if version == u64::from(CURRENT_UI_STATE_VERSION) => Some(value),
            _ => None,
        },
    };

    let Some(migrated) = migrated else {
        return UiState::default();
    };

    serde_json::from_value::<UiState>(migrated)
        .map(UiState::normalized)
        .unwrap_or_default()
}

fn migrate_v0_to_v1(value: Value) -> Value {
    let Some(legacy) = value.as_object() else {
        return Value::Object(Map::new());
    };

    let mut out = Map::new();
    out.insert("version".to_string(), json!(CURRENT_UI_STATE_VERSION));

    let mut window = Map::new();
    if let Some(source) = legacy.get("window").and_then(Value::as_object) {
        for key in ["x", "y", "width", "height"] {
            if let Some(value) = source.get(key) {
                window.insert(key.to_string(), value.clone());
            }
        }
    }
    for (source_key, target_key) in [
        ("windowX", "x"),
        ("window_x", "x"),
        ("windowY", "y"),
        ("window_y", "y"),
        ("windowWidth", "width"),
        ("window_width", "width"),
        ("windowHeight", "height"),
        ("window_height", "height"),
        ("x", "x"),
        ("y", "y"),
        ("width", "width"),
        ("height", "height"),
    ] {
        if let Some(value) = legacy.get(source_key) {
            window
                .entry(target_key.to_string())
                .or_insert_with(|| value.clone());
        }
    }
    if !window.is_empty() {
        out.insert("window".to_string(), Value::Object(window));
    }

    if let Some(value) = legacy
        .get("selectedTab")
        .or_else(|| legacy.get("selected_tab"))
    {
        out.insert("selectedTab".to_string(), value.clone());
    }
    if let Some(value) = legacy
        .get("expandedProjects")
        .or_else(|| legacy.get("expanded_projects"))
    {
        out.insert("expandedProjects".to_string(), value.clone());
    }
    if let Some(value) = legacy.get("sort") {
        if let Some(source) = value.as_object() {
            let mut sort = Map::new();
            if let Some(field) = source.get("field") {
                sort.insert("field".to_string(), field.clone());
            }
            if let Some(direction) = source.get("direction") {
                sort.insert("direction".to_string(), direction.clone());
            }
            if !sort.is_empty() {
                out.insert("sort".to_string(), Value::Object(sort));
            }
        } else {
            out.insert("sort".to_string(), value.clone());
        }
    }

    Value::Object(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_window_constraints() {
        let state = UiState::default();

        assert_eq!(state.version, CURRENT_UI_STATE_VERSION);
        assert_eq!(
            state.window,
            WindowGeometry {
                x: None,
                y: None,
                width: DEFAULT_WINDOW_WIDTH,
                height: DEFAULT_WINDOW_HEIGHT,
            }
        );
        assert_eq!(state.selected_tab, TabId::Activity);
        assert!(state.expanded_projects.is_empty());
        assert_eq!(state.sort.field, SortField::Updated);
        assert_eq!(state.sort.direction, SortDirection::Desc);
    }

    #[test]
    fn serializes_ui_state_with_camel_case_fields() {
        let value = serde_json::to_value(UiState::default()).unwrap();

        assert_eq!(value["version"], json!(1));
        assert_eq!(value["window"]["width"], json!(420.0));
        assert_eq!(value["window"]["height"], json!(640.0));
        assert!(value["window"]["x"].is_null());
        assert_eq!(value["selectedTab"], json!("activity"));
        assert_eq!(value["expandedProjects"], json!([]));
        assert_eq!(value["sort"]["field"], json!("updated"));
        assert_eq!(value["sort"]["direction"], json!("desc"));
        let serialized = value.to_string();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("secret"));
    }

    #[test]
    fn partial_v1_ui_state_uses_defaults_for_missing_fields() {
        let state = parse_ui_state(
            r#"{"version":1,"window":{"x":15.0,"width":500.0},"selectedTab":"tasks"}"#,
        );

        assert_eq!(state.window.x, Some(15.0));
        assert_eq!(state.window.y, None);
        assert_eq!(state.window.width, 500.0);
        assert_eq!(state.window.height, DEFAULT_WINDOW_HEIGHT);
        assert_eq!(state.selected_tab, TabId::Tasks);
        assert!(state.expanded_projects.is_empty());
        assert_eq!(state.sort, SortPreference::default());
    }

    #[test]
    fn migrates_legacy_flat_ui_state() {
        let raw = r#"{
            "windowX": 10,
            "windowY": 20,
            "windowWidth": 512,
            "windowHeight": 700,
            "selected_tab": "profile",
            "expanded_projects": ["PVT_1", "PVT_2", "PVT_1", ""],
            "sort": {"field": "title", "direction": "asc"},
            "token": "ghp_hidden"
        }"#;

        let state = parse_ui_state(raw);

        assert_eq!(state.version, CURRENT_UI_STATE_VERSION);
        assert_eq!(state.window.x, Some(10.0));
        assert_eq!(state.window.y, Some(20.0));
        assert_eq!(state.window.width, 512.0);
        assert_eq!(state.window.height, 700.0);
        assert_eq!(state.selected_tab, TabId::Profile);
        assert_eq!(state.expanded_projects, vec!["PVT_1", "PVT_2"]);
        assert_eq!(state.sort.field, SortField::Title);
        assert_eq!(state.sort.direction, SortDirection::Asc);

        let serialized = serde_json::to_string(&state).unwrap();
        assert!(!serialized.contains("token"));
        assert!(!serialized.contains("ghp_hidden"));
    }

    #[test]
    fn migrates_version_zero_nested_window_and_snake_aliases() {
        let state = parse_ui_state_value(json!({
            "version": 0,
            "window": {"x": 1, "y": 2, "width": 800, "height": 900},
            "selected_tab": "tasks",
            "expanded_projects": ["P1"]
        }));

        assert_eq!(state.version, CURRENT_UI_STATE_VERSION);
        assert_eq!(state.window.x, Some(1.0));
        assert_eq!(state.window.height, 900.0);
        assert_eq!(state.selected_tab, TabId::Tasks);
        assert_eq!(state.expanded_projects, vec!["P1"]);
    }

    #[test]
    fn corrupt_and_unsupported_ui_state_falls_back_to_defaults() {
        assert_eq!(parse_ui_state("{ broken"), UiState::default());
        assert_eq!(parse_ui_state("null"), UiState::default());
        assert_eq!(
            parse_ui_state_value(json!({"version": 1, "selectedTab": "settings"})),
            UiState::default()
        );
        assert_eq!(
            parse_ui_state_value(json!({"version": 7, "selectedTab": "tasks"})),
            UiState::default()
        );
    }

    #[test]
    fn geometry_and_expanded_projects_are_normalized() {
        let mut state = parse_ui_state_value(json!({
            "version": 1,
            "window": {"x": -10, "y": 5, "width": 100, "height": 0},
            "expandedProjects": ["  PVT_1  ", "PVT_1", "", "PVT_2"]
        }));

        assert_eq!(state.window.x, Some(-10.0));
        assert_eq!(state.window.width, MIN_WINDOW_WIDTH);
        assert_eq!(state.window.height, DEFAULT_WINDOW_HEIGHT);
        assert_eq!(state.expanded_projects, vec!["PVT_1", "PVT_2"]);

        state.window.x = Some(f64::NAN);
        state.window = state.window.normalized();
        assert_eq!(state.window.x, None);
    }

    #[test]
    fn token_fields_in_v1_ui_state_are_ignored() {
        let state =
            parse_ui_state(r#"{"version":1,"selectedTab":"tasks","accessToken":"secret-token"}"#);
        assert_eq!(state.selected_tab, TabId::Tasks);

        let serialized = serde_json::to_string(&state).unwrap();
        assert!(!serialized.contains("accessToken"));
        assert!(!serialized.contains("secret-token"));
    }
}

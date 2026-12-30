use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::cache::{CacheError, CacheReadSnapshot};
use crate::state::AppState;
use crate::storage::{AppConfig, Storage, UiState};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppStatus {
    pub backend_version: String,
    pub shutting_down: bool,
    pub background_worker_running: bool,
    pub heartbeat: u64,
}

impl AppStatus {
    pub fn from_state(state: &AppState) -> Self {
        Self {
            backend_version: env!("CARGO_PKG_VERSION").to_string(),
            shutting_down: state.is_shutting_down(),
            background_worker_running: state.background_worker_running(),
            heartbeat: state.heartbeat(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    NotImplemented,
    Internal,
    Cache,
    Storage,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandError {
    pub code: ErrorCode,
    pub message: String,
}

impl CommandError {
    pub fn not_implemented() -> Self {
        Self {
            code: ErrorCode::NotImplemented,
            message: "GitHub integration is not implemented in the skeleton build".to_string(),
        }
    }

    pub fn storage(message: impl Into<String>) -> Self {
        Self {
            code: ErrorCode::Storage,
            message: message.into(),
        }
    }
}

impl From<CacheError> for CommandError {
    fn from(error: CacheError) -> Self {
        Self {
            code: ErrorCode::Cache,
            message: error.to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionState {
    pub connected: bool,
    pub username: Option<String>,
}

#[tauri::command]
pub fn get_app_status(state: State<'_, Arc<AppState>>) -> AppStatus {
    AppStatus::from_state(state.inner().as_ref())
}

#[tauri::command]
pub fn connect_github() -> Result<ConnectionState, CommandError> {
    Err(CommandError::not_implemented())
}

#[tauri::command]
pub fn get_cache_snapshot(
    state: State<'_, Arc<AppState>>,
) -> Result<CacheReadSnapshot, CommandError> {
    let cache = state.cache().map_err(|message| CommandError {
        code: ErrorCode::Cache,
        message,
    })?;
    cache.read_snapshot(None).map_err(CommandError::from)
}

#[tauri::command]
pub fn get_config(storage: State<'_, Arc<Storage>>) -> AppConfig {
    storage.load_config()
}

#[tauri::command]
pub fn save_config(
    config: AppConfig,
    storage: State<'_, Arc<Storage>>,
) -> Result<AppConfig, CommandError> {
    storage
        .save_config(&config)
        .map_err(|error| CommandError::storage(error.to_string()))
}

#[tauri::command]
pub fn get_ui_state(storage: State<'_, Arc<Storage>>) -> UiState {
    storage.load_ui_state()
}

#[tauri::command]
pub fn save_ui_state(
    ui_state: UiState,
    storage: State<'_, Arc<Storage>>,
) -> Result<UiState, CommandError> {
    storage
        .save_ui_state(&ui_state)
        .map_err(|error| CommandError::storage(error.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn connect_github_returns_structured_not_implemented_error() {
        let error = connect_github().expect_err("GitHub integration must not be implemented yet");

        assert_eq!(error.code, ErrorCode::NotImplemented);
        assert!(error.message.contains("not implemented"));
    }

    #[test]
    fn errors_serialize_for_the_frontend_contract() {
        let payload = serde_json::to_value(CommandError::not_implemented()).unwrap();

        assert_eq!(payload["code"], json!("not_implemented"));
        assert!(payload["message"]
            .as_str()
            .is_some_and(|message| !message.is_empty()));
    }

    #[test]
    fn app_status_serializes_with_camel_case_fields() {
        let state = AppState::new();
        let payload = serde_json::to_value(AppStatus::from_state(&state)).unwrap();

        assert_eq!(payload["backendVersion"], json!(env!("CARGO_PKG_VERSION")));
        assert_eq!(payload["shuttingDown"], json!(false));
        assert_eq!(payload["backgroundWorkerRunning"], json!(false));
        assert_eq!(payload["heartbeat"], json!(0));
    }

    #[test]
    fn app_status_reflects_shutdown_state() {
        let state = AppState::new();
        state.shutdown();
        let status = AppStatus::from_state(&state);

        assert!(status.shutting_down);
        assert!(!status.background_worker_running);
    }

    #[test]
    fn cache_errors_serialize_for_the_frontend_contract() {
        let payload = serde_json::to_value(CommandError::from(CacheError::InvalidData(
            "fixture warning".to_string(),
        )))
        .unwrap();

        assert_eq!(payload["code"], json!("cache"));
        assert!(payload["message"]
            .as_str()
            .is_some_and(|message| message.contains("fixture warning")));
    }

    #[test]
    fn storage_errors_serialize_with_storage_code() {
        let payload = serde_json::to_value(CommandError::storage("disk full")).unwrap();

        assert_eq!(payload["code"], json!("storage"));
        assert_eq!(payload["message"], json!("disk full"));
    }
}

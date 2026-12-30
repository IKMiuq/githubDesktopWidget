use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tauri::State;

use crate::cache::{CacheError, CacheReadSnapshot};
use crate::state::AppState;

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
}

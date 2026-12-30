mod config;
mod ui_state;

pub use config::{AppConfig, Language, Theme, CURRENT_CONFIG_VERSION};
pub use ui_state::{SortDirection, SortField, SortPreference, TabId, UiState};

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoragePaths {
    config_dir: PathBuf,
    cache_dir: PathBuf,
}

impl StoragePaths {
    pub fn new(config_dir: impl Into<PathBuf>, cache_dir: impl Into<PathBuf>) -> Self {
        Self {
            config_dir: config_dir.into(),
            cache_dir: cache_dir.into(),
        }
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn cache_dir(&self) -> &Path {
        &self.cache_dir
    }

    pub fn config_file(&self) -> PathBuf {
        self.config_dir.join("config.json")
    }

    pub fn ui_state_file(&self) -> PathBuf {
        self.config_dir.join("ui-state.json")
    }
}

#[derive(Debug)]
pub enum StorageError {
    Io { path: PathBuf, source: io::Error },
    Serialize(serde_json::Error),
}

impl fmt::Display for StorageError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(formatter, "failed to write {}: {source}", path.display())
            }
            Self::Serialize(error) => {
                write!(formatter, "failed to serialize storage data: {error}")
            }
        }
    }
}

impl std::error::Error for StorageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Serialize(error) => Some(error),
        }
    }
}

#[derive(Debug)]
pub struct Storage {
    paths: StoragePaths,
    write_lock: Mutex<()>,
}

impl Storage {
    pub fn new(paths: StoragePaths) -> Self {
        Self {
            paths,
            write_lock: Mutex::new(()),
        }
    }

    pub fn paths(&self) -> &StoragePaths {
        &self.paths
    }

    pub fn load_config(&self) -> AppConfig {
        match fs::read_to_string(self.paths.config_file()) {
            Ok(raw) => config::parse_config(&raw),
            Err(_) => AppConfig::default(),
        }
    }

    pub fn save_config(&self, config: &AppConfig) -> Result<AppConfig, StorageError> {
        let normalized = config.clone().normalized();
        self.write_json(&self.paths.config_file(), &normalized)?;
        Ok(normalized)
    }

    pub fn load_ui_state(&self) -> UiState {
        match fs::read_to_string(self.paths.ui_state_file()) {
            Ok(raw) => ui_state::parse_ui_state(&raw),
            Err(_) => UiState::default(),
        }
    }

    pub fn save_ui_state(&self, ui_state: &UiState) -> Result<UiState, StorageError> {
        let normalized = ui_state.clone().normalized();
        self.write_json(&self.paths.ui_state_file(), &normalized)?;
        Ok(normalized)
    }

    fn write_json<T: Serialize>(&self, path: &Path, value: &T) -> Result<(), StorageError> {
        let _guard = self
            .write_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());

        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|source| StorageError::Io {
            path: parent.to_path_buf(),
            source,
        })?;

        let mut bytes = serde_json::to_vec_pretty(value).map_err(StorageError::Serialize)?;
        bytes.push(b'\n');

        let temp_path = temp_path(path);
        if let Err(source) = fs::write(&temp_path, bytes) {
            let _ = fs::remove_file(&temp_path);
            return Err(StorageError::Io {
                path: temp_path,
                source,
            });
        }
        if let Err(source) = fs::rename(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(StorageError::Io {
                path: path.to_path_buf(),
                source,
            });
        }
        Ok(())
    }
}

fn temp_path(path: &Path) -> PathBuf {
    let mut temp = path.as_os_str().to_os_string();
    temp.push(".tmp");
    PathBuf::from(temp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};

    static NEXT_TEMP_ID: AtomicU64 = AtomicU64::new(0);

    struct TempRoot {
        path: PathBuf,
    }

    impl TempRoot {
        fn new(label: &str) -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock must be after the unix epoch")
                .as_nanos();
            let id = NEXT_TEMP_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "github-widget-storage-{label}-{}-{nonce}-{id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("temp test root must be created");
            Self { path }
        }

        fn storage(&self) -> Storage {
            Storage::new(StoragePaths::new(
                self.path.join("config"),
                self.path.join("cache"),
            ))
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn sample_config() -> AppConfig {
        AppConfig {
            theme: Theme::Dark,
            language: Language::Ru,
            refresh_intervals: config::RefreshIntervals {
                activity: 90,
                ..config::RefreshIntervals::default()
            },
            opacity: 0.65,
            scale: 1.25,
            autostart: true,
            notification_categories: config::NotificationCategories {
                mentions: false,
                review_requests: false,
                ..config::NotificationCategories::default()
            },
            ..AppConfig::default()
        }
    }

    fn sample_ui_state() -> UiState {
        UiState {
            window: ui_state::WindowGeometry {
                x: Some(40.0),
                y: Some(64.0),
                width: 512.0,
                height: 720.0,
            },
            selected_tab: TabId::Tasks,
            expanded_projects: vec!["PVT_1".to_string(), "PVT_2".to_string()],
            sort: SortPreference {
                field: SortField::Title,
                direction: SortDirection::Asc,
            },
            ..UiState::default()
        }
    }

    #[test]
    fn missing_files_return_defaults_without_creating_files() {
        let root = TempRoot::new("missing");
        let storage = root.storage();

        assert_eq!(storage.load_config(), AppConfig::default());
        assert_eq!(storage.load_ui_state(), UiState::default());
        assert!(!storage.paths().config_file().exists());
        assert!(!storage.paths().ui_state_file().exists());
    }

    #[test]
    fn changes_survive_restart() {
        let root = TempRoot::new("restart");
        let storage = root.storage();
        let saved_config = storage.save_config(&sample_config()).unwrap();
        let saved_ui_state = storage.save_ui_state(&sample_ui_state()).unwrap();

        let restarted = root.storage();

        assert_eq!(restarted.load_config(), saved_config);
        assert_eq!(restarted.load_ui_state(), saved_ui_state);
        assert_eq!(restarted.load_config().theme, Theme::Dark);
        assert_eq!(restarted.load_ui_state().selected_tab, TabId::Tasks);
        assert_ne!(
            restarted.paths().config_file(),
            restarted.paths().ui_state_file()
        );
    }

    #[test]
    fn corrupt_ui_state_does_not_damage_config_or_cache() {
        let root = TempRoot::new("corrupt-ui");
        let storage = root.storage();
        let saved_config = storage.save_config(&sample_config()).unwrap();

        let cache_dir = storage.paths().cache_dir().to_path_buf();
        fs::create_dir_all(&cache_dir).unwrap();
        let cache_file = cache_dir.join("cache.sqlite");
        fs::write(&cache_file, b"durable-cache-bytes").unwrap();

        let config_before = fs::read(storage.paths().config_file()).unwrap();
        fs::write(storage.paths().ui_state_file(), b"{ not valid json").unwrap();

        assert_eq!(storage.load_config(), saved_config);
        assert_eq!(storage.load_ui_state(), UiState::default());
        assert_eq!(
            fs::read(storage.paths().config_file()).unwrap(),
            config_before
        );
        assert_eq!(fs::read(&cache_file).unwrap(), b"durable-cache-bytes");

        let repaired_ui = storage.save_ui_state(&sample_ui_state()).unwrap();
        assert_eq!(storage.load_ui_state(), repaired_ui);
        assert_eq!(
            fs::read(storage.paths().config_file()).unwrap(),
            config_before
        );
        assert_eq!(fs::read(&cache_file).unwrap(), b"durable-cache-bytes");
    }

    #[test]
    fn corrupt_config_does_not_damage_ui_state_or_cache() {
        let root = TempRoot::new("corrupt-config");
        let storage = root.storage();
        let saved_ui_state = storage.save_ui_state(&sample_ui_state()).unwrap();

        let cache_dir = storage.paths().cache_dir().to_path_buf();
        fs::create_dir_all(&cache_dir).unwrap();
        let cache_file = cache_dir.join("cache.sqlite");
        fs::write(&cache_file, b"durable-cache-bytes").unwrap();

        let ui_before = fs::read(storage.paths().ui_state_file()).unwrap();
        fs::write(storage.paths().config_file(), b"\0\0\0").unwrap();

        assert_eq!(storage.load_config(), AppConfig::default());
        assert_eq!(storage.load_ui_state(), saved_ui_state);
        assert_eq!(
            fs::read(storage.paths().ui_state_file()).unwrap(),
            ui_before
        );
        assert_eq!(fs::read(&cache_file).unwrap(), b"durable-cache-bytes");

        let repaired_config = storage.save_config(&sample_config()).unwrap();
        assert_eq!(storage.load_config(), repaired_config);
        assert_eq!(
            fs::read(storage.paths().ui_state_file()).unwrap(),
            ui_before
        );
        assert_eq!(fs::read(&cache_file).unwrap(), b"durable-cache-bytes");
    }

    #[test]
    fn legacy_config_is_migrated_and_rewritten_without_secrets() {
        let root = TempRoot::new("legacy");
        let storage = root.storage();
        fs::create_dir_all(storage.paths().config_dir()).unwrap();
        fs::write(
            storage.paths().config_file(),
            r#"{
                "theme": "light",
                "refreshInterval": 150,
                "notificationCategories": {"mentions": false},
                "token": "ghp_secret"
            }"#,
        )
        .unwrap();

        let migrated = storage.load_config();
        assert_eq!(migrated.version, CURRENT_CONFIG_VERSION);
        assert_eq!(migrated.theme, Theme::Light);
        assert_eq!(migrated.refresh_intervals.tasks, 150);
        assert!(!migrated.notification_categories.mentions);

        let persisted = storage.save_config(&migrated).unwrap();
        assert_eq!(persisted, migrated);

        let raw = fs::read_to_string(storage.paths().config_file()).unwrap();
        assert!(!raw.contains("token"));
        assert!(!raw.contains("ghp_secret"));
        let value: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["version"], serde_json::json!(1));
        assert_eq!(storage.load_config(), migrated);
    }

    #[test]
    fn saving_over_corrupt_config_recovers_a_valid_file() {
        let root = TempRoot::new("recovery");
        let storage = root.storage();
        fs::create_dir_all(storage.paths().config_dir()).unwrap();
        fs::write(storage.paths().config_file(), b"{ truncated").unwrap();

        assert_eq!(storage.load_config(), AppConfig::default());
        let saved = storage.save_config(&sample_config()).unwrap();

        assert_eq!(storage.load_config(), saved);
        let value: serde_json::Value =
            serde_json::from_slice(&fs::read(storage.paths().config_file()).unwrap()).unwrap();
        assert_eq!(value["version"], serde_json::json!(1));
    }

    #[test]
    fn saves_use_separate_files_and_clean_up_temp_files() {
        let root = TempRoot::new("layout");
        let storage = root.storage();

        storage.save_config(&AppConfig::default()).unwrap();
        assert!(storage.paths().config_file().exists());
        assert!(!storage.paths().ui_state_file().exists());
        assert!(!temp_path(&storage.paths().config_file()).exists());

        storage.save_ui_state(&UiState::default()).unwrap();
        assert!(storage.paths().ui_state_file().exists());
        assert!(!temp_path(&storage.paths().ui_state_file()).exists());

        let mut names: Vec<String> = fs::read_dir(storage.paths().config_dir())
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec!["config.json".to_string(), "ui-state.json".to_string()]
        );
    }
}

//! Local SQLite cache for GitHub data.
//!
//! The cache lives in its own database file and never stores settings or
//! credentials. Synchronized collections are replaced transactionally, while a
//! failed sync leaves the previous cached rows in place. `sync_metadata` keeps
//! the last successful sync time so the UI can mark data as stale without
//! blocking on the network.
//!
//! Before any pending schema migration the database is backed up next to the
//! main file as `<database>.backup`. If a migration fails, its transaction is
//! rolled back and the original file is left intact together with that backup.
//! A subsequent open that detects database corruption moves the corrupt file
//! aside as `<database>.corrupt-<timestamp>` and restores the last backup.

mod backup;
mod migrations;
mod models;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use rusqlite::{params, Connection, ErrorCode, OptionalExtension, Row, TransactionBehavior};

pub use backup::backup_path;
pub use migrations::LATEST_VERSION;
pub use models::*;

pub type Result<T> = std::result::Result<T, CacheError>;

#[derive(Debug)]
pub enum CacheError {
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
    MigrationFailed {
        from: u32,
        to: u32,
        reason: String,
        backup_path: Option<PathBuf>,
    },
    UnsupportedSchema {
        found: u32,
        supported: u32,
    },
    MigrationChecksumMismatch {
        version: u32,
    },
    Corrupt {
        path: Option<PathBuf>,
        reason: String,
    },
    BackupFailed {
        path: PathBuf,
        reason: String,
    },
    InvalidBackup {
        path: PathBuf,
        reason: String,
    },
    InvalidData(String),
}

impl CacheError {
    pub fn is_corruption(&self) -> bool {
        match self {
            Self::Corrupt { .. } => true,
            Self::Sqlite(error) => is_sqlite_corruption(error),
            _ => false,
        }
    }

    fn classify_file_error(path: &Path, error: CacheError) -> CacheError {
        if error.is_corruption() && !matches!(error, Self::Corrupt { .. }) {
            CacheError::Corrupt {
                path: Some(path.to_path_buf()),
                reason: error.to_string(),
            }
        } else {
            error
        }
    }
}

impl std::fmt::Display for CacheError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "cache I/O error: {error}"),
            Self::Sqlite(error) => write!(formatter, "cache SQLite error: {error}"),
            Self::MigrationFailed {
                from,
                to,
                reason,
                backup_path,
            } => match backup_path {
                Some(path) => write!(
                    formatter,
                    "cache migration from version {from} to {to} failed: {reason} (backup: {})",
                    path.display()
                ),
                None => write!(
                    formatter,
                    "cache migration from version {from} to {to} failed: {reason}"
                ),
            },
            Self::UnsupportedSchema { found, supported } => write!(
                formatter,
                "cache schema version {found} is newer than the supported version {supported}"
            ),
            Self::MigrationChecksumMismatch { version } => write!(
                formatter,
                "cache migration checksum mismatch for version {version}"
            ),
            Self::Corrupt { path, reason } => match path {
                Some(path) => write!(
                    formatter,
                    "cache database {} is corrupt: {reason}",
                    path.display()
                ),
                None => write!(formatter, "cache database is corrupt: {reason}"),
            },
            Self::BackupFailed { path, reason } => {
                write!(
                    formatter,
                    "cache backup {} failed: {reason}",
                    path.display()
                )
            }
            Self::InvalidBackup { path, reason } => {
                write!(
                    formatter,
                    "cache backup {} is invalid: {reason}",
                    path.display()
                )
            }
            Self::InvalidData(reason) => write!(formatter, "cache data is invalid: {reason}"),
        }
    }
}

impl std::error::Error for CacheError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            Self::Sqlite(error) => Some(error),
            _ => None,
        }
    }
}

impl From<std::io::Error> for CacheError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<rusqlite::Error> for CacheError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Sqlite(error)
    }
}

pub struct Cache {
    conn: Mutex<Connection>,
    path: Option<PathBuf>,
    schema_version: u32,
    recovered_from_backup: bool,
}

impl std::fmt::Debug for Cache {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Cache")
            .field("path", &self.path)
            .field("schema_version", &self.schema_version)
            .field("recovered_from_backup", &self.recovered_from_backup)
            .finish()
    }
}

impl Cache {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let path = path.as_ref();
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }

        match Self::open_initialized(path) {
            Ok(cache) => Ok(cache),
            Err(error) if error.is_corruption() => {
                let backup = backup::backup_path(path);
                if !backup.exists() {
                    return Err(error);
                }
                backup::move_corrupt_aside(path)?;
                backup::restore_backup(path).map_err(|restore_error| CacheError::Corrupt {
                    path: Some(path.to_path_buf()),
                    reason: format!("{error}; restoring backup failed: {restore_error}"),
                })?;
                let mut cache =
                    Self::open_initialized(path).map_err(|retry_error| CacheError::Corrupt {
                        path: Some(path.to_path_buf()),
                        reason: format!(
                            "{error}; restored backup could not be opened: {retry_error}"
                        ),
                    })?;
                cache.recovered_from_backup = true;
                Ok(cache)
            }
            Err(error) => Err(error),
        }
    }

    pub fn open_in_memory() -> Result<Self> {
        let mut conn = Connection::open_in_memory()?;
        Self::configure_connection(&conn, false)?;
        verify_integrity(&conn, None)?;
        let outcome = migrations::migrate(&mut conn, None)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: None,
            schema_version: outcome.to_version,
            recovered_from_backup: false,
        })
    }

    fn open_initialized(path: &Path) -> Result<Self> {
        let mut conn = Connection::open(path)
            .map_err(|error| CacheError::classify_file_error(path, error.into()))?;
        Self::configure_connection(&conn, true)
            .map_err(|error| CacheError::classify_file_error(path, error))?;
        verify_integrity(&conn, Some(path))
            .map_err(|error| CacheError::classify_file_error(path, error))?;
        let outcome = migrations::migrate(&mut conn, Some(path))
            .map_err(|error| CacheError::classify_file_error(path, error))?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: Some(path.to_path_buf()),
            schema_version: outcome.to_version,
            recovered_from_backup: false,
        })
    }

    fn configure_connection(conn: &Connection, file_backed: bool) -> Result<()> {
        conn.busy_timeout(Duration::from_secs(5))?;
        conn.pragma_update(None, "foreign_keys", "ON")?;
        if file_backed {
            conn.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
            conn.pragma_update(None, "synchronous", "NORMAL")?;
        }
        Ok(())
    }

    fn connection(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn schema_version(&self) -> u32 {
        self.schema_version
    }

    pub fn recovered_from_backup(&self) -> bool {
        self.recovered_from_backup
    }

    /// Refreshes the `<database>.backup` snapshot next to a file-backed cache.
    pub fn refresh_backup(&self) -> Result<Option<PathBuf>> {
        let Some(path) = self.path.as_deref() else {
            return Ok(None);
        };
        let conn = self.connection();
        backup::create_backup(&conn, path).map(Some)
    }

    /// Restores the verified `<database>.backup` file over `path`.
    pub fn restore_backup(path: impl AsRef<Path>) -> Result<PathBuf> {
        backup::restore_backup(path.as_ref())
    }

    pub fn upsert_account(&self, account: &Account) -> Result<()> {
        let conn = self.connection();
        upsert_account_row(&conn, account)
    }

    pub fn get_account(&self, account_id: i64) -> Result<Option<Account>> {
        let conn = self.connection();
        get_account_row(&conn, account_id)
    }

    pub fn list_accounts(&self) -> Result<Vec<Account>> {
        let conn = self.connection();
        list_accounts_rows(&conn)
    }

    pub fn delete_account(&self, account_id: i64) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute("DELETE FROM accounts WHERE id = ?1", params![account_id])? > 0)
    }

    pub fn upsert_repository(&self, repository: &Repository) -> Result<()> {
        let conn = self.connection();
        upsert_repository_row(&conn, repository)
    }

    pub fn get_repository(&self, repository_id: i64) -> Result<Option<Repository>> {
        let conn = self.connection();
        get_repository_row(&conn, repository_id)
    }

    pub fn list_repositories(&self, account_id: i64) -> Result<Vec<Repository>> {
        let conn = self.connection();
        list_repositories_rows(&conn, account_id)
    }

    pub fn delete_repository(&self, repository_id: i64) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute(
            "DELETE FROM repositories WHERE id = ?1",
            params![repository_id],
        )? > 0)
    }

    pub fn upsert_project(&self, project: &Project) -> Result<()> {
        let conn = self.connection();
        upsert_project_row(&conn, project)
    }

    pub fn get_project(&self, project_id: &str) -> Result<Option<Project>> {
        let conn = self.connection();
        get_project_row(&conn, project_id)
    }

    pub fn list_projects(&self, account_id: i64) -> Result<Vec<Project>> {
        let conn = self.connection();
        list_projects_rows(&conn, account_id)
    }

    pub fn delete_project(&self, project_id: &str) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute("DELETE FROM projects WHERE id = ?1", params![project_id])? > 0)
    }

    pub fn upsert_project_item(&self, item: &ProjectItem) -> Result<()> {
        let conn = self.connection();
        upsert_project_item_row(&conn, item)
    }

    pub fn list_project_items(&self, project_id: &str) -> Result<Vec<ProjectItem>> {
        let conn = self.connection();
        list_project_items_rows(&conn, project_id)
    }

    pub fn delete_project_item(
        &self,
        project_id: &str,
        item_type: &str,
        item_id: &str,
    ) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute(
            "DELETE FROM project_items
             WHERE project_id = ?1 AND item_type = ?2 AND item_id = ?3",
            params![project_id, item_type, item_id],
        )? > 0)
    }

    pub fn upsert_issue(&self, issue: &Issue) -> Result<()> {
        let conn = self.connection();
        upsert_issue_row(&conn, issue)
    }

    pub fn get_issue(&self, issue_id: i64) -> Result<Option<Issue>> {
        let conn = self.connection();
        get_issue_row(&conn, issue_id)
    }

    pub fn list_issues(&self, account_id: i64) -> Result<Vec<Issue>> {
        let conn = self.connection();
        list_issues_rows(&conn, account_id)
    }

    pub fn delete_issue(&self, issue_id: i64) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute("DELETE FROM issues WHERE id = ?1", params![issue_id])? > 0)
    }

    pub fn upsert_pull_request(&self, pull_request: &PullRequest) -> Result<()> {
        let conn = self.connection();
        upsert_pull_request_row(&conn, pull_request)
    }

    pub fn get_pull_request(&self, pull_request_id: i64) -> Result<Option<PullRequest>> {
        let conn = self.connection();
        get_pull_request_row(&conn, pull_request_id)
    }

    pub fn list_pull_requests(&self, account_id: i64) -> Result<Vec<PullRequest>> {
        let conn = self.connection();
        list_pull_requests_rows(&conn, account_id)
    }

    pub fn delete_pull_request(&self, pull_request_id: i64) -> Result<bool> {
        let conn = self.connection();
        Ok(conn.execute(
            "DELETE FROM pull_requests WHERE id = ?1",
            params![pull_request_id],
        )? > 0)
    }

    pub fn upsert_activity_snapshot(&self, snapshot: &ActivitySnapshot) -> Result<()> {
        let conn = self.connection();
        upsert_activity_snapshot_row(&conn, snapshot)
    }

    pub fn list_activity_snapshots(&self, account_id: i64) -> Result<Vec<ActivitySnapshot>> {
        let conn = self.connection();
        list_activity_snapshots_rows(&conn, account_id)
    }

    pub fn upsert_activity_event(&self, event: &ActivityEvent) -> Result<()> {
        let conn = self.connection();
        upsert_activity_event_row(&conn, event)
    }

    pub fn list_activity_events(&self, account_id: i64, limit: u32) -> Result<Vec<ActivityEvent>> {
        let conn = self.connection();
        list_activity_events_rows(&conn, account_id, limit)
    }

    pub fn get_sync_metadata(
        &self,
        account_id: i64,
        resource: &str,
    ) -> Result<Option<SyncMetadata>> {
        let conn = self.connection();
        get_sync_metadata_row(&conn, account_id, resource)
    }

    pub fn list_sync_metadata(&self, account_id: i64) -> Result<Vec<SyncMetadata>> {
        let conn = self.connection();
        list_sync_metadata_rows(&conn, account_id)
    }

    pub fn record_sync_success(
        &self,
        account_id: i64,
        resource: &str,
        at: &str,
        etag: Option<&str>,
        cursor: Option<&str>,
        items_synced: i64,
    ) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO sync_metadata (
                account_id, resource, last_attempted_at, last_succeeded_at,
                cursor, etag, status, last_error, items_synced
             ) VALUES (?1, ?2, ?3, ?3, ?4, ?5, 'ok', NULL, ?6)
             ON CONFLICT(account_id, resource) DO UPDATE SET
                last_attempted_at = excluded.last_attempted_at,
                last_succeeded_at = excluded.last_succeeded_at,
                cursor = excluded.cursor,
                etag = excluded.etag,
                status = 'ok',
                last_error = NULL,
                items_synced = excluded.items_synced",
            params![account_id, resource, at, cursor, etag, items_synced],
        )?;
        Ok(())
    }

    pub fn record_sync_failure(
        &self,
        account_id: i64,
        resource: &str,
        at: &str,
        error: &str,
    ) -> Result<()> {
        let conn = self.connection();
        conn.execute(
            "INSERT INTO sync_metadata (
                account_id, resource, last_attempted_at, status, last_error
             ) VALUES (?1, ?2, ?3, 'error', ?4)
             ON CONFLICT(account_id, resource) DO UPDATE SET
                last_attempted_at = excluded.last_attempted_at,
                status = 'error',
                last_error = excluded.last_error",
            params![account_id, resource, at, error],
        )?;
        Ok(())
    }

    /// Replaces all cached data for a snapshot's account in a single
    /// transaction. Existing rows for that account that are absent from the
    /// snapshot are removed; sync metadata is preserved.
    pub fn replace_snapshot(&self, snapshot: &CacheSnapshot) -> Result<()> {
        validate_snapshot_accounts(snapshot)?;
        let mut conn = self.connection();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let account_id = snapshot.account.id;

        upsert_account_row(&transaction, &snapshot.account)?;
        transaction.execute(
            "DELETE FROM project_items
             WHERE project_id IN (SELECT id FROM projects WHERE account_id = ?1)",
            params![account_id],
        )?;
        transaction.execute(
            "DELETE FROM activity_events WHERE account_id = ?1",
            params![account_id],
        )?;
        transaction.execute(
            "DELETE FROM activity_snapshots WHERE account_id = ?1",
            params![account_id],
        )?;
        transaction.execute(
            "DELETE FROM pull_requests WHERE account_id = ?1",
            params![account_id],
        )?;
        transaction.execute(
            "DELETE FROM issues WHERE account_id = ?1",
            params![account_id],
        )?;
        transaction.execute(
            "DELETE FROM projects WHERE account_id = ?1",
            params![account_id],
        )?;
        transaction.execute(
            "DELETE FROM repositories WHERE account_id = ?1",
            params![account_id],
        )?;

        for repository in &snapshot.repositories {
            upsert_repository_row(&transaction, repository)?;
        }
        for project in &snapshot.projects {
            upsert_project_row(&transaction, project)?;
        }
        for issue in &snapshot.issues {
            upsert_issue_row(&transaction, issue)?;
        }
        for pull_request in &snapshot.pull_requests {
            upsert_pull_request_row(&transaction, pull_request)?;
        }
        for item in &snapshot.project_items {
            upsert_project_item_row(&transaction, item)?;
        }
        for activity_snapshot in &snapshot.activity_snapshots {
            upsert_activity_snapshot_row(&transaction, activity_snapshot)?;
        }
        for event in &snapshot.activity_events {
            upsert_activity_event_row(&transaction, event)?;
        }

        transaction.commit()?;
        Ok(())
    }

    /// Removes activity snapshots whose day is before `cutoff` (`YYYY-MM-DD`)
    /// and activity events whose UTC date is before `cutoff`.
    pub fn prune_activity_before(&self, account_id: i64, cutoff: &str) -> Result<usize> {
        let mut conn = self.connection();
        let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let snapshots = transaction.execute(
            "DELETE FROM activity_snapshots WHERE account_id = ?1 AND day < ?2",
            params![account_id, cutoff],
        )?;
        let events = transaction.execute(
            "DELETE FROM activity_events
             WHERE account_id = ?1 AND substr(occurred_at, 1, 10) < ?2",
            params![account_id, cutoff],
        )?;
        transaction.commit()?;
        Ok(snapshots + events)
    }

    pub fn search(&self, account_id: i64, query: &str, limit: u32) -> Result<Vec<SearchHit>> {
        let Some(fts_query) = fts_query(query) else {
            return Ok(Vec::new());
        };
        let conn = self.connection();
        let mut statement = conn.prepare(
            "SELECT entity_type, entity_id, title,
                    snippet(search_index, -1, '[', ']', '…', 12)
             FROM search_index
             WHERE search_index MATCH ?1 AND account_id = ?2
             ORDER BY rank
             LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![fts_query, account_id, i64::from(limit.clamp(1, 200))],
            |row| {
                Ok(SearchHit {
                    entity_type: row.get(0)?,
                    entity_id: row.get(1)?,
                    title: row.get(2)?,
                    snippet: row.get(3)?,
                })
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Reads the cached data for one account, or for the most recently
    /// synchronized account when `account_id` is `None`. This only touches the
    /// local database and never performs network requests.
    pub fn read_snapshot(&self, account_id: Option<i64>) -> Result<CacheReadSnapshot> {
        let conn = self.connection();
        let account = match account_id {
            Some(id) => get_account_row(&conn, id)?,
            None => {
                let selected: Option<i64> = conn
                    .query_row(
                        "SELECT id FROM accounts ORDER BY synced_at DESC, id ASC LIMIT 1",
                        [],
                        |row| row.get(0),
                    )
                    .optional()?;
                match selected {
                    Some(id) => get_account_row(&conn, id)?,
                    None => None,
                }
            }
        };
        let Some(account) = account else {
            return Ok(CacheReadSnapshot::empty(self.schema_version));
        };
        let account_id = account.id;
        Ok(CacheReadSnapshot {
            schema_version: self.schema_version,
            account: Some(account),
            repositories: list_repositories_rows(&conn, account_id)?,
            projects: list_projects_rows(&conn, account_id)?,
            project_items: list_project_items_for_account_rows(&conn, account_id)?,
            issues: list_issues_rows(&conn, account_id)?,
            pull_requests: list_pull_requests_rows(&conn, account_id)?,
            activity_snapshots: list_activity_snapshots_rows(&conn, account_id)?,
            activity_events: list_activity_events_rows(&conn, account_id, 500)?,
            sync_metadata: list_sync_metadata_rows(&conn, account_id)?,
        })
    }
}

fn is_sqlite_corruption(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::SqliteFailure(code, _)
            if matches!(code.code, ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

fn verify_integrity(conn: &Connection, path: Option<&Path>) -> Result<()> {
    let mut statement = conn.prepare("PRAGMA quick_check")?;
    let mut rows = statement.query([])?;
    let mut saw_row = false;
    while let Some(row) = rows.next()? {
        saw_row = true;
        let value: String = row.get(0)?;
        if value != "ok" {
            return Err(CacheError::Corrupt {
                path: path.map(Path::to_path_buf),
                reason: format!("PRAGMA quick_check reported: {value}"),
            });
        }
    }
    if !saw_row {
        return Err(CacheError::Corrupt {
            path: path.map(Path::to_path_buf),
            reason: "PRAGMA quick_check returned no rows".to_string(),
        });
    }
    Ok(())
}

fn boolean(value: bool) -> i64 {
    if value {
        1
    } else {
        0
    }
}

fn validate_snapshot_accounts(snapshot: &CacheSnapshot) -> Result<()> {
    let account_id = snapshot.account.id;
    let mismatched = snapshot
        .repositories
        .iter()
        .map(|item| (item.account_id, "repository"))
        .chain(
            snapshot
                .projects
                .iter()
                .map(|item| (item.account_id, "project")),
        )
        .chain(
            snapshot
                .issues
                .iter()
                .map(|item| (item.account_id, "issue")),
        )
        .chain(
            snapshot
                .pull_requests
                .iter()
                .map(|item| (item.account_id, "pull_request")),
        )
        .chain(
            snapshot
                .activity_snapshots
                .iter()
                .map(|item| (item.account_id, "activity_snapshot")),
        )
        .chain(
            snapshot
                .activity_events
                .iter()
                .map(|item| (item.account_id, "activity_event")),
        )
        .find(|(item_account_id, _)| *item_account_id != account_id);

    if let Some((other_account_id, entity)) = mismatched {
        return Err(CacheError::InvalidData(format!(
            "{entity} belongs to account {other_account_id}, expected {account_id}"
        )));
    }

    let repository_ids: HashSet<i64> = snapshot.repositories.iter().map(|item| item.id).collect();
    let project_ids: HashSet<&str> = snapshot
        .projects
        .iter()
        .map(|item| item.id.as_str())
        .collect();

    if let Some(issue) = snapshot
        .issues
        .iter()
        .find(|item| !repository_ids.contains(&item.repository_id))
    {
        return Err(CacheError::InvalidData(format!(
            "issue {} references repository {} missing from the snapshot",
            issue.id, issue.repository_id
        )));
    }
    if let Some(pull_request) = snapshot
        .pull_requests
        .iter()
        .find(|item| !repository_ids.contains(&item.repository_id))
    {
        return Err(CacheError::InvalidData(format!(
            "pull request {} references repository {} missing from the snapshot",
            pull_request.id, pull_request.repository_id
        )));
    }
    if let Some(item) = snapshot
        .project_items
        .iter()
        .find(|item| !project_ids.contains(item.project_id.as_str()))
    {
        return Err(CacheError::InvalidData(format!(
            "project item {} references project {} missing from the snapshot",
            item.item_id, item.project_id
        )));
    }
    if let Some(item) = snapshot.project_items.iter().find(|item| {
        item.repository_id
            .is_some_and(|repository_id| !repository_ids.contains(&repository_id))
    }) {
        return Err(CacheError::InvalidData(format!(
            "project item {} references a repository missing from the snapshot",
            item.item_id
        )));
    }
    if let Some(event) = snapshot.activity_events.iter().find(|event| {
        event
            .repository_id
            .is_some_and(|repository_id| !repository_ids.contains(&repository_id))
    }) {
        return Err(CacheError::InvalidData(format!(
            "activity event {} references a repository missing from the snapshot",
            event.id
        )));
    }
    Ok(())
}

fn fts_query(query: &str) -> Option<String> {
    let tokens: Vec<String> = query
        .split_whitespace()
        .filter(|token| !token.is_empty())
        .map(|token| format!("\"{}\"*", token.replace('"', "\"\"")))
        .collect();
    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" AND "))
    }
}

fn upsert_account_row(conn: &Connection, account: &Account) -> Result<()> {
    conn.execute(
        "INSERT INTO accounts (
            id, username, name, avatar_url, html_url, email, bio, company,
            location, public_repos, followers, following
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            username = excluded.username,
            name = excluded.name,
            avatar_url = excluded.avatar_url,
            html_url = excluded.html_url,
            email = excluded.email,
            bio = excluded.bio,
            company = excluded.company,
            location = excluded.location,
            public_repos = excluded.public_repos,
            followers = excluded.followers,
            following = excluded.following,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            account.id,
            account.username,
            account.name,
            account.avatar_url,
            account.html_url,
            account.email,
            account.bio,
            account.company,
            account.location,
            account.public_repos,
            account.followers,
            account.following,
        ],
    )?;
    Ok(())
}

fn map_account(row: &Row<'_>) -> rusqlite::Result<Account> {
    Ok(Account {
        id: row.get("id")?,
        username: row.get("username")?,
        name: row.get("name")?,
        avatar_url: row.get("avatar_url")?,
        html_url: row.get("html_url")?,
        email: row.get("email")?,
        bio: row.get("bio")?,
        company: row.get("company")?,
        location: row.get("location")?,
        public_repos: row.get("public_repos")?,
        followers: row.get("followers")?,
        following: row.get("following")?,
    })
}

fn get_account_row(conn: &Connection, account_id: i64) -> Result<Option<Account>> {
    Ok(conn
        .query_row(
            "SELECT * FROM accounts WHERE id = ?1",
            params![account_id],
            map_account,
        )
        .optional()?)
}

fn list_accounts_rows(conn: &Connection) -> Result<Vec<Account>> {
    let mut statement = conn.prepare("SELECT * FROM accounts ORDER BY id ASC")?;
    let rows = statement.query_map([], map_account)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_repository_row(conn: &Connection, repository: &Repository) -> Result<()> {
    conn.execute(
        "INSERT INTO repositories (
            id, account_id, owner_login, name, full_name, description, html_url,
            private, fork, archived, default_branch, language, stargazers_count,
            forks_count, open_issues_count, pushed_at, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18)
         ON CONFLICT(id) DO UPDATE SET
            account_id = excluded.account_id,
            owner_login = excluded.owner_login,
            name = excluded.name,
            full_name = excluded.full_name,
            description = excluded.description,
            html_url = excluded.html_url,
            private = excluded.private,
            fork = excluded.fork,
            archived = excluded.archived,
            default_branch = excluded.default_branch,
            language = excluded.language,
            stargazers_count = excluded.stargazers_count,
            forks_count = excluded.forks_count,
            open_issues_count = excluded.open_issues_count,
            pushed_at = excluded.pushed_at,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            repository.id,
            repository.account_id,
            repository.owner_login,
            repository.name,
            repository.full_name,
            repository.description,
            repository.html_url,
            boolean(repository.private),
            boolean(repository.fork),
            boolean(repository.archived),
            repository.default_branch,
            repository.language,
            repository.stargazers_count,
            repository.forks_count,
            repository.open_issues_count,
            repository.pushed_at,
            repository.created_at,
            repository.updated_at,
        ],
    )?;
    Ok(())
}

fn map_repository(row: &Row<'_>) -> rusqlite::Result<Repository> {
    Ok(Repository {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        owner_login: row.get("owner_login")?,
        name: row.get("name")?,
        full_name: row.get("full_name")?,
        description: row.get("description")?,
        html_url: row.get("html_url")?,
        private: row.get::<_, i64>("private")? != 0,
        fork: row.get::<_, i64>("fork")? != 0,
        archived: row.get::<_, i64>("archived")? != 0,
        default_branch: row.get("default_branch")?,
        language: row.get("language")?,
        stargazers_count: row.get("stargazers_count")?,
        forks_count: row.get("forks_count")?,
        open_issues_count: row.get("open_issues_count")?,
        pushed_at: row.get("pushed_at")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn get_repository_row(conn: &Connection, repository_id: i64) -> Result<Option<Repository>> {
    Ok(conn
        .query_row(
            "SELECT * FROM repositories WHERE id = ?1",
            params![repository_id],
            map_repository,
        )
        .optional()?)
}

fn list_repositories_rows(conn: &Connection, account_id: i64) -> Result<Vec<Repository>> {
    let mut statement = conn.prepare(
        "SELECT * FROM repositories
         WHERE account_id = ?1
         ORDER BY updated_at DESC, full_name COLLATE NOCASE ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_repository)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_project_row(conn: &Connection, project: &Project) -> Result<()> {
    conn.execute(
        "INSERT INTO projects (
            id, account_id, number, owner_login, owner_type, title, description,
            html_url, state, closed, is_private, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
            account_id = excluded.account_id,
            number = excluded.number,
            owner_login = excluded.owner_login,
            owner_type = excluded.owner_type,
            title = excluded.title,
            description = excluded.description,
            html_url = excluded.html_url,
            state = excluded.state,
            closed = excluded.closed,
            is_private = excluded.is_private,
            updated_at = excluded.updated_at,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            project.id,
            project.account_id,
            project.number,
            project.owner_login,
            project.owner_type,
            project.title,
            project.description,
            project.html_url,
            project.state,
            boolean(project.closed),
            boolean(project.is_private),
            project.updated_at,
        ],
    )?;
    Ok(())
}

fn map_project(row: &Row<'_>) -> rusqlite::Result<Project> {
    Ok(Project {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        number: row.get("number")?,
        owner_login: row.get("owner_login")?,
        owner_type: row.get("owner_type")?,
        title: row.get("title")?,
        description: row.get("description")?,
        html_url: row.get("html_url")?,
        state: row.get("state")?,
        closed: row.get::<_, i64>("closed")? != 0,
        is_private: row.get::<_, i64>("is_private")? != 0,
        updated_at: row.get("updated_at")?,
    })
}

fn get_project_row(conn: &Connection, project_id: &str) -> Result<Option<Project>> {
    Ok(conn
        .query_row(
            "SELECT * FROM projects WHERE id = ?1",
            params![project_id],
            map_project,
        )
        .optional()?)
}

fn list_projects_rows(conn: &Connection, account_id: i64) -> Result<Vec<Project>> {
    let mut statement = conn.prepare(
        "SELECT * FROM projects
         WHERE account_id = ?1
         ORDER BY updated_at DESC, title COLLATE NOCASE ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_project)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_project_item_row(conn: &Connection, item: &ProjectItem) -> Result<()> {
    conn.execute(
        "INSERT INTO project_items (
            project_id, item_type, item_id, repository_id, number, status,
            priority, created_at, updated_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT(project_id, item_type, item_id) DO UPDATE SET
            repository_id = excluded.repository_id,
            number = excluded.number,
            status = excluded.status,
            priority = excluded.priority,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            item.project_id,
            item.item_type,
            item.item_id,
            item.repository_id,
            item.number,
            item.status,
            item.priority,
            item.created_at,
            item.updated_at,
        ],
    )?;
    Ok(())
}

fn map_project_item(row: &Row<'_>) -> rusqlite::Result<ProjectItem> {
    Ok(ProjectItem {
        project_id: row.get("project_id")?,
        item_type: row.get("item_type")?,
        item_id: row.get("item_id")?,
        repository_id: row.get("repository_id")?,
        number: row.get("number")?,
        status: row.get("status")?,
        priority: row.get("priority")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn list_project_items_rows(conn: &Connection, project_id: &str) -> Result<Vec<ProjectItem>> {
    let mut statement = conn.prepare(
        "SELECT * FROM project_items
         WHERE project_id = ?1
         ORDER BY status COLLATE NOCASE ASC, updated_at DESC, item_id ASC",
    )?;
    let rows = statement.query_map(params![project_id], map_project_item)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn list_project_items_for_account_rows(
    conn: &Connection,
    account_id: i64,
) -> Result<Vec<ProjectItem>> {
    let mut statement = conn.prepare(
        "SELECT project_items.* FROM project_items
         JOIN projects ON projects.id = project_items.project_id
         WHERE projects.account_id = ?1
         ORDER BY project_items.project_id ASC, project_items.status COLLATE NOCASE ASC,
                  project_items.updated_at DESC, project_items.item_id ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_project_item)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_issue_row(conn: &Connection, issue: &Issue) -> Result<()> {
    conn.execute(
        "INSERT INTO issues (
            id, account_id, repository_id, number, title, body, state,
            state_reason, html_url, author_login, assignees_json, labels_json,
            comments_count, is_assigned_to_me, created_at, updated_at, closed_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
         ON CONFLICT(id) DO UPDATE SET
            account_id = excluded.account_id,
            repository_id = excluded.repository_id,
            number = excluded.number,
            title = excluded.title,
            body = excluded.body,
            state = excluded.state,
            state_reason = excluded.state_reason,
            html_url = excluded.html_url,
            author_login = excluded.author_login,
            assignees_json = excluded.assignees_json,
            labels_json = excluded.labels_json,
            comments_count = excluded.comments_count,
            is_assigned_to_me = excluded.is_assigned_to_me,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            closed_at = excluded.closed_at,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            issue.id,
            issue.account_id,
            issue.repository_id,
            issue.number,
            issue.title,
            issue.body,
            issue.state,
            issue.state_reason,
            issue.html_url,
            issue.author_login,
            issue.assignees_json,
            issue.labels_json,
            issue.comments_count,
            boolean(issue.is_assigned_to_me),
            issue.created_at,
            issue.updated_at,
            issue.closed_at,
        ],
    )?;
    Ok(())
}

fn map_issue(row: &Row<'_>) -> rusqlite::Result<Issue> {
    Ok(Issue {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        repository_id: row.get("repository_id")?,
        number: row.get("number")?,
        title: row.get("title")?,
        body: row.get("body")?,
        state: row.get("state")?,
        state_reason: row.get("state_reason")?,
        html_url: row.get("html_url")?,
        author_login: row.get("author_login")?,
        assignees_json: row.get("assignees_json")?,
        labels_json: row.get("labels_json")?,
        comments_count: row.get("comments_count")?,
        is_assigned_to_me: row.get::<_, i64>("is_assigned_to_me")? != 0,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        closed_at: row.get("closed_at")?,
    })
}

fn get_issue_row(conn: &Connection, issue_id: i64) -> Result<Option<Issue>> {
    Ok(conn
        .query_row(
            "SELECT * FROM issues WHERE id = ?1",
            params![issue_id],
            map_issue,
        )
        .optional()?)
}

fn list_issues_rows(conn: &Connection, account_id: i64) -> Result<Vec<Issue>> {
    let mut statement = conn.prepare(
        "SELECT * FROM issues
         WHERE account_id = ?1
         ORDER BY updated_at DESC, repository_id ASC, number ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_issue)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_pull_request_row(conn: &Connection, pull_request: &PullRequest) -> Result<()> {
    conn.execute(
        "INSERT INTO pull_requests (
            id, account_id, repository_id, number, title, body, state, draft,
            merged, html_url, author_login, head_ref, base_ref,
            requested_reviewers_json, labels_json, comments_count,
            is_assigned_to_me, is_review_requested, created_at, updated_at,
            merged_at, closed_at
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19, ?20, ?21, ?22)
         ON CONFLICT(id) DO UPDATE SET
            account_id = excluded.account_id,
            repository_id = excluded.repository_id,
            number = excluded.number,
            title = excluded.title,
            body = excluded.body,
            state = excluded.state,
            draft = excluded.draft,
            merged = excluded.merged,
            html_url = excluded.html_url,
            author_login = excluded.author_login,
            head_ref = excluded.head_ref,
            base_ref = excluded.base_ref,
            requested_reviewers_json = excluded.requested_reviewers_json,
            labels_json = excluded.labels_json,
            comments_count = excluded.comments_count,
            is_assigned_to_me = excluded.is_assigned_to_me,
            is_review_requested = excluded.is_review_requested,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            merged_at = excluded.merged_at,
            closed_at = excluded.closed_at,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            pull_request.id,
            pull_request.account_id,
            pull_request.repository_id,
            pull_request.number,
            pull_request.title,
            pull_request.body,
            pull_request.state,
            boolean(pull_request.draft),
            boolean(pull_request.merged),
            pull_request.html_url,
            pull_request.author_login,
            pull_request.head_ref,
            pull_request.base_ref,
            pull_request.requested_reviewers_json,
            pull_request.labels_json,
            pull_request.comments_count,
            boolean(pull_request.is_assigned_to_me),
            boolean(pull_request.is_review_requested),
            pull_request.created_at,
            pull_request.updated_at,
            pull_request.merged_at,
            pull_request.closed_at,
        ],
    )?;
    Ok(())
}

fn map_pull_request(row: &Row<'_>) -> rusqlite::Result<PullRequest> {
    Ok(PullRequest {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        repository_id: row.get("repository_id")?,
        number: row.get("number")?,
        title: row.get("title")?,
        body: row.get("body")?,
        state: row.get("state")?,
        draft: row.get::<_, i64>("draft")? != 0,
        merged: row.get::<_, i64>("merged")? != 0,
        html_url: row.get("html_url")?,
        author_login: row.get("author_login")?,
        head_ref: row.get("head_ref")?,
        base_ref: row.get("base_ref")?,
        requested_reviewers_json: row.get("requested_reviewers_json")?,
        labels_json: row.get("labels_json")?,
        comments_count: row.get("comments_count")?,
        is_assigned_to_me: row.get::<_, i64>("is_assigned_to_me")? != 0,
        is_review_requested: row.get::<_, i64>("is_review_requested")? != 0,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
        merged_at: row.get("merged_at")?,
        closed_at: row.get("closed_at")?,
    })
}

fn get_pull_request_row(conn: &Connection, pull_request_id: i64) -> Result<Option<PullRequest>> {
    Ok(conn
        .query_row(
            "SELECT * FROM pull_requests WHERE id = ?1",
            params![pull_request_id],
            map_pull_request,
        )
        .optional()?)
}

fn list_pull_requests_rows(conn: &Connection, account_id: i64) -> Result<Vec<PullRequest>> {
    let mut statement = conn.prepare(
        "SELECT * FROM pull_requests
         WHERE account_id = ?1
         ORDER BY updated_at DESC, repository_id ASC, number ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_pull_request)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_activity_snapshot_row(conn: &Connection, snapshot: &ActivitySnapshot) -> Result<()> {
    conn.execute(
        "INSERT INTO activity_snapshots (account_id, day, contribution_count, level)
         VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT(account_id, day) DO UPDATE SET
            contribution_count = excluded.contribution_count,
            level = excluded.level,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            snapshot.account_id,
            snapshot.day,
            snapshot.contribution_count,
            snapshot.level,
        ],
    )?;
    Ok(())
}

fn map_activity_snapshot(row: &Row<'_>) -> rusqlite::Result<ActivitySnapshot> {
    Ok(ActivitySnapshot {
        account_id: row.get("account_id")?,
        day: row.get("day")?,
        contribution_count: row.get("contribution_count")?,
        level: row.get("level")?,
    })
}

fn list_activity_snapshots_rows(
    conn: &Connection,
    account_id: i64,
) -> Result<Vec<ActivitySnapshot>> {
    let mut statement = conn.prepare(
        "SELECT * FROM activity_snapshots
         WHERE account_id = ?1
         ORDER BY day ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_activity_snapshot)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_activity_event_row(conn: &Connection, event: &ActivityEvent) -> Result<()> {
    conn.execute(
        "INSERT INTO activity_events (
            id, account_id, event_type, actor_login, repository_id,
            repository_name, title, html_url, occurred_at, payload_json
         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
         ON CONFLICT(id) DO UPDATE SET
            account_id = excluded.account_id,
            event_type = excluded.event_type,
            actor_login = excluded.actor_login,
            repository_id = excluded.repository_id,
            repository_name = excluded.repository_name,
            title = excluded.title,
            html_url = excluded.html_url,
            occurred_at = excluded.occurred_at,
            payload_json = excluded.payload_json,
            synced_at = strftime('%Y-%m-%dT%H:%M:%fZ', 'now')",
        params![
            event.id,
            event.account_id,
            event.event_type,
            event.actor_login,
            event.repository_id,
            event.repository_name,
            event.title,
            event.html_url,
            event.occurred_at,
            event.payload_json,
        ],
    )?;
    Ok(())
}

fn map_activity_event(row: &Row<'_>) -> rusqlite::Result<ActivityEvent> {
    Ok(ActivityEvent {
        id: row.get("id")?,
        account_id: row.get("account_id")?,
        event_type: row.get("event_type")?,
        actor_login: row.get("actor_login")?,
        repository_id: row.get("repository_id")?,
        repository_name: row.get("repository_name")?,
        title: row.get("title")?,
        html_url: row.get("html_url")?,
        occurred_at: row.get("occurred_at")?,
        payload_json: row.get("payload_json")?,
    })
}

fn list_activity_events_rows(
    conn: &Connection,
    account_id: i64,
    limit: u32,
) -> Result<Vec<ActivityEvent>> {
    let mut statement = conn.prepare(
        "SELECT * FROM activity_events
         WHERE account_id = ?1
         ORDER BY occurred_at DESC, id ASC
         LIMIT ?2",
    )?;
    let rows = statement.query_map(
        params![account_id, i64::from(limit.clamp(1, 5000))],
        map_activity_event,
    )?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn map_sync_metadata(row: &Row<'_>) -> rusqlite::Result<SyncMetadata> {
    Ok(SyncMetadata {
        account_id: row.get("account_id")?,
        resource: row.get("resource")?,
        last_attempted_at: row.get("last_attempted_at")?,
        last_succeeded_at: row.get("last_succeeded_at")?,
        cursor: row.get("cursor")?,
        etag: row.get("etag")?,
        status: row.get("status")?,
        last_error: row.get("last_error")?,
        items_synced: row.get("items_synced")?,
    })
}

fn get_sync_metadata_row(
    conn: &Connection,
    account_id: i64,
    resource: &str,
) -> Result<Option<SyncMetadata>> {
    Ok(conn
        .query_row(
            "SELECT * FROM sync_metadata WHERE account_id = ?1 AND resource = ?2",
            params![account_id, resource],
            map_sync_metadata,
        )
        .optional()?)
}

fn list_sync_metadata_rows(conn: &Connection, account_id: i64) -> Result<Vec<SyncMetadata>> {
    let mut statement = conn.prepare(
        "SELECT * FROM sync_metadata
         WHERE account_id = ?1
         ORDER BY resource ASC",
    )?;
    let rows = statement.query_map(params![account_id], map_sync_metadata)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

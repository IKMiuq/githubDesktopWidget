use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OpenFlags};

use super::{CacheError, Result};

pub fn backup_path(db_path: &Path) -> PathBuf {
    with_suffix(db_path, ".backup")
}

pub fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut value = path.as_os_str().to_os_string();
    value.push(suffix);
    PathBuf::from(value)
}

fn path_to_sql_string(path: &Path) -> Result<String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| CacheError::BackupFailed {
            path: path.to_path_buf(),
            reason: "database path is not valid UTF-8".to_string(),
        })
}

/// Creates a consistent snapshot of the current database next to the main file.
///
/// The snapshot is written to a temporary file first and only then renamed over
/// the previous backup, so an interrupted backup never replaces a good copy.
pub fn create_backup(conn: &Connection, db_path: &Path) -> Result<PathBuf> {
    let target = backup_path(db_path);
    let temporary = with_suffix(db_path, ".backup.tmp");

    if temporary.exists() {
        fs::remove_file(&temporary).map_err(|error| CacheError::BackupFailed {
            path: temporary.clone(),
            reason: error.to_string(),
        })?;
    }

    let temporary_sql = path_to_sql_string(&temporary)?;
    conn.execute("VACUUM INTO ?1", params![temporary_sql])
        .map_err(|error| CacheError::BackupFailed {
            path: target.clone(),
            reason: error.to_string(),
        })?;

    if target.exists() {
        fs::remove_file(&target).map_err(|error| CacheError::BackupFailed {
            path: target.clone(),
            reason: error.to_string(),
        })?;
    }
    fs::rename(&temporary, &target).map_err(|error| CacheError::BackupFailed {
        path: target.clone(),
        reason: error.to_string(),
    })?;

    Ok(target)
}

pub fn backup_is_valid(backup_path: &Path) -> bool {
    let Ok(metadata) = fs::metadata(backup_path) else {
        return false;
    };
    if metadata.len() == 0 {
        return false;
    }

    let Ok(conn) = Connection::open_with_flags(
        backup_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) else {
        return false;
    };

    quick_check_ok(&conn)
}

pub fn quick_check_ok(conn: &Connection) -> bool {
    let mut statement = match conn.prepare("PRAGMA quick_check") {
        Ok(statement) => statement,
        Err(_) => return false,
    };
    let rows = match statement.query_map([], |row| row.get::<_, String>(0)) {
        Ok(rows) => rows,
        Err(_) => return false,
    };
    let mut saw_row = false;
    for row in rows {
        saw_row = true;
        match row {
            Ok(value) if value == "ok" => {}
            _ => return false,
        }
    }
    saw_row
}

/// Moves a corrupt database and its sidecar files aside without deleting them.
pub fn move_corrupt_aside(db_path: &Path) -> Result<PathBuf> {
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis())
        .unwrap_or(0);
    let mut destination = with_suffix(db_path, &format!(".corrupt-{timestamp}"));
    let mut counter = 1u32;
    while destination.exists() {
        destination = with_suffix(db_path, &format!(".corrupt-{timestamp}-{counter}"));
        counter += 1;
    }

    fs::rename(db_path, &destination).map_err(|error| CacheError::BackupFailed {
        path: destination.clone(),
        reason: format!("failed to move corrupt database aside: {error}"),
    })?;

    for sidecar_suffix in ["-wal", "-shm"] {
        let sidecar = with_suffix(db_path, sidecar_suffix);
        if sidecar.exists() {
            let sidecar_destination = with_suffix(&destination, sidecar_suffix);
            let _ = fs::rename(&sidecar, &sidecar_destination);
        }
    }

    Ok(destination)
}

/// Restores the verified `.backup` file over the main database path.
pub fn restore_backup(db_path: &Path) -> Result<PathBuf> {
    let backup = backup_path(db_path);
    if !backup_is_valid(&backup) {
        return Err(CacheError::InvalidBackup {
            path: backup,
            reason: "backup file is missing or failed SQLite quick_check".to_string(),
        });
    }

    let temporary = with_suffix(db_path, ".restore.tmp");
    if temporary.exists() {
        fs::remove_file(&temporary).map_err(|error| CacheError::BackupFailed {
            path: temporary.clone(),
            reason: error.to_string(),
        })?;
    }
    fs::copy(&backup, &temporary).map_err(|error| CacheError::BackupFailed {
        path: temporary.clone(),
        reason: error.to_string(),
    })?;

    for sidecar_suffix in ["-wal", "-shm"] {
        let sidecar = with_suffix(db_path, sidecar_suffix);
        if sidecar.exists() {
            let _ = fs::remove_file(sidecar);
        }
    }

    if cfg!(windows) && db_path.exists() {
        let _ = fs::remove_file(db_path);
    }
    fs::rename(&temporary, db_path).map_err(|error| CacheError::BackupFailed {
        path: db_path.to_path_buf(),
        reason: error.to_string(),
    })?;

    Ok(backup)
}

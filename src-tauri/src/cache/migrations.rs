use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, TransactionBehavior};

use super::{backup, CacheError, Result};

pub const LATEST_VERSION: u32 = 2;

pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

const MIGRATION_1_SQL: &str = r#"
CREATE TABLE accounts (
    id INTEGER PRIMARY KEY,
    username TEXT NOT NULL UNIQUE,
    name TEXT,
    avatar_url TEXT,
    html_url TEXT,
    email TEXT,
    bio TEXT,
    company TEXT,
    location TEXT,
    public_repos INTEGER NOT NULL DEFAULT 0,
    followers INTEGER NOT NULL DEFAULT 0,
    following INTEGER NOT NULL DEFAULT 0,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);

CREATE TABLE repositories (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    owner_login TEXT NOT NULL,
    name TEXT NOT NULL,
    full_name TEXT NOT NULL,
    description TEXT,
    html_url TEXT NOT NULL,
    private INTEGER NOT NULL DEFAULT 0,
    fork INTEGER NOT NULL DEFAULT 0,
    archived INTEGER NOT NULL DEFAULT 0,
    default_branch TEXT,
    language TEXT,
    stargazers_count INTEGER NOT NULL DEFAULT 0,
    forks_count INTEGER NOT NULL DEFAULT 0,
    open_issues_count INTEGER NOT NULL DEFAULT 0,
    pushed_at TEXT,
    created_at TEXT,
    updated_at TEXT,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (account_id, full_name)
);
CREATE INDEX idx_repositories_account_updated
    ON repositories (account_id, updated_at DESC);
CREATE INDEX idx_repositories_full_name
    ON repositories (full_name COLLATE NOCASE);

CREATE TABLE projects (
    id TEXT PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    owner_login TEXT NOT NULL,
    owner_type TEXT NOT NULL DEFAULT 'User',
    title TEXT NOT NULL,
    description TEXT,
    html_url TEXT,
    state TEXT,
    closed INTEGER NOT NULL DEFAULT 0,
    is_private INTEGER NOT NULL DEFAULT 0,
    updated_at TEXT,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (owner_login, number)
);
CREATE INDEX idx_projects_account_updated
    ON projects (account_id, updated_at DESC);
CREATE INDEX idx_projects_title
    ON projects (title COLLATE NOCASE);

CREATE TABLE issues (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    repository_id INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    body TEXT,
    state TEXT NOT NULL,
    state_reason TEXT,
    html_url TEXT NOT NULL,
    author_login TEXT,
    assignees_json TEXT NOT NULL DEFAULT '[]',
    labels_json TEXT NOT NULL DEFAULT '[]',
    comments_count INTEGER NOT NULL DEFAULT 0,
    is_assigned_to_me INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    closed_at TEXT,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (repository_id, number)
);
CREATE INDEX idx_issues_account_state_updated
    ON issues (account_id, state, updated_at DESC);
CREATE INDEX idx_issues_repository_number
    ON issues (repository_id, number);
CREATE INDEX idx_issues_updated
    ON issues (updated_at DESC);
CREATE INDEX idx_issues_title_nocase
    ON issues (title COLLATE NOCASE);

CREATE TABLE pull_requests (
    id INTEGER PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    repository_id INTEGER NOT NULL REFERENCES repositories(id) ON DELETE CASCADE,
    number INTEGER NOT NULL,
    title TEXT NOT NULL,
    body TEXT,
    state TEXT NOT NULL,
    draft INTEGER NOT NULL DEFAULT 0,
    merged INTEGER NOT NULL DEFAULT 0,
    html_url TEXT NOT NULL,
    author_login TEXT,
    head_ref TEXT,
    base_ref TEXT,
    requested_reviewers_json TEXT NOT NULL DEFAULT '[]',
    labels_json TEXT NOT NULL DEFAULT '[]',
    comments_count INTEGER NOT NULL DEFAULT 0,
    is_assigned_to_me INTEGER NOT NULL DEFAULT 0,
    is_review_requested INTEGER NOT NULL DEFAULT 0,
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    merged_at TEXT,
    closed_at TEXT,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    UNIQUE (repository_id, number)
);
CREATE INDEX idx_pull_requests_account_state_updated
    ON pull_requests (account_id, state, updated_at DESC);
CREATE INDEX idx_pull_requests_repository_number
    ON pull_requests (repository_id, number);
CREATE INDEX idx_pull_requests_updated
    ON pull_requests (updated_at DESC);
CREATE INDEX idx_pull_requests_title_nocase
    ON pull_requests (title COLLATE NOCASE);

CREATE TABLE activity_snapshots (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    day TEXT NOT NULL,
    contribution_count INTEGER NOT NULL DEFAULT 0,
    level INTEGER NOT NULL DEFAULT 0,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (account_id, day)
);
CREATE INDEX idx_activity_snapshots_account_day
    ON activity_snapshots (account_id, day);

CREATE TABLE activity_events (
    id TEXT PRIMARY KEY,
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    event_type TEXT NOT NULL,
    actor_login TEXT,
    repository_id INTEGER REFERENCES repositories(id) ON DELETE SET NULL,
    repository_name TEXT,
    title TEXT,
    html_url TEXT,
    occurred_at TEXT NOT NULL,
    payload_json TEXT,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))
);
CREATE INDEX idx_activity_events_account_occurred
    ON activity_events (account_id, occurred_at DESC);
CREATE INDEX idx_activity_events_type_occurred
    ON activity_events (event_type, occurred_at DESC);

CREATE TABLE sync_metadata (
    account_id INTEGER NOT NULL REFERENCES accounts(id) ON DELETE CASCADE,
    resource TEXT NOT NULL,
    last_attempted_at TEXT,
    last_succeeded_at TEXT,
    cursor TEXT,
    etag TEXT,
    status TEXT NOT NULL DEFAULT 'pending',
    last_error TEXT,
    items_synced INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (account_id, resource)
);
CREATE INDEX idx_sync_metadata_status
    ON sync_metadata (status);
"#;

const MIGRATION_2_SQL: &str = r#"
CREATE TABLE project_items (
    project_id TEXT NOT NULL REFERENCES projects(id) ON DELETE CASCADE,
    item_type TEXT NOT NULL CHECK (item_type IN ('issue', 'pull_request', 'draft_issue')),
    item_id TEXT NOT NULL,
    repository_id INTEGER REFERENCES repositories(id) ON DELETE SET NULL,
    number INTEGER,
    status TEXT,
    priority INTEGER,
    created_at TEXT,
    updated_at TEXT,
    synced_at TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%fZ', 'now')),
    PRIMARY KEY (project_id, item_type, item_id)
);
CREATE INDEX idx_project_items_project_status
    ON project_items (project_id, status);
CREATE INDEX idx_project_items_repository_number
    ON project_items (repository_id, number);
CREATE INDEX idx_issues_account_assignee_updated
    ON issues (account_id, is_assigned_to_me, updated_at DESC);
CREATE INDEX idx_pull_requests_account_review_updated
    ON pull_requests (account_id, is_review_requested, updated_at DESC);
CREATE INDEX idx_activity_events_account_type_occurred
    ON activity_events (account_id, event_type, occurred_at DESC);

CREATE VIRTUAL TABLE search_index USING fts5(
    entity_type UNINDEXED,
    entity_id UNINDEXED,
    account_id UNINDEXED,
    title,
    body,
    tokenize = 'unicode61'
);

INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
SELECT 'repository', CAST(id AS TEXT), account_id, full_name, COALESCE(description, '')
FROM repositories;
INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
SELECT 'project', id, account_id, title, COALESCE(description, '')
FROM projects;
INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
SELECT 'issue', CAST(id AS TEXT), account_id, title, COALESCE(body, '')
FROM issues;
INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
SELECT 'pull_request', CAST(id AS TEXT), account_id, title, COALESCE(body, '')
FROM pull_requests;

CREATE TRIGGER repositories_search_insert AFTER INSERT ON repositories BEGIN
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('repository', CAST(new.id AS TEXT), new.account_id, new.full_name, COALESCE(new.description, ''));
END;
CREATE TRIGGER repositories_search_update AFTER UPDATE OF full_name, description, account_id ON repositories BEGIN
    DELETE FROM search_index WHERE entity_type = 'repository' AND entity_id = CAST(old.id AS TEXT);
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('repository', CAST(new.id AS TEXT), new.account_id, new.full_name, COALESCE(new.description, ''));
END;
CREATE TRIGGER repositories_search_delete AFTER DELETE ON repositories BEGIN
    DELETE FROM search_index WHERE entity_type = 'repository' AND entity_id = CAST(old.id AS TEXT);
END;

CREATE TRIGGER projects_search_insert AFTER INSERT ON projects BEGIN
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('project', new.id, new.account_id, new.title, COALESCE(new.description, ''));
END;
CREATE TRIGGER projects_search_update AFTER UPDATE OF title, description, account_id ON projects BEGIN
    DELETE FROM search_index WHERE entity_type = 'project' AND entity_id = old.id;
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('project', new.id, new.account_id, new.title, COALESCE(new.description, ''));
END;
CREATE TRIGGER projects_search_delete AFTER DELETE ON projects BEGIN
    DELETE FROM search_index WHERE entity_type = 'project' AND entity_id = old.id;
END;

CREATE TRIGGER issues_search_insert AFTER INSERT ON issues BEGIN
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('issue', CAST(new.id AS TEXT), new.account_id, new.title, COALESCE(new.body, ''));
END;
CREATE TRIGGER issues_search_update AFTER UPDATE OF title, body, account_id ON issues BEGIN
    DELETE FROM search_index WHERE entity_type = 'issue' AND entity_id = CAST(old.id AS TEXT);
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('issue', CAST(new.id AS TEXT), new.account_id, new.title, COALESCE(new.body, ''));
END;
CREATE TRIGGER issues_search_delete AFTER DELETE ON issues BEGIN
    DELETE FROM search_index WHERE entity_type = 'issue' AND entity_id = CAST(old.id AS TEXT);
END;

CREATE TRIGGER pull_requests_search_insert AFTER INSERT ON pull_requests BEGIN
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('pull_request', CAST(new.id AS TEXT), new.account_id, new.title, COALESCE(new.body, ''));
END;
CREATE TRIGGER pull_requests_search_update AFTER UPDATE OF title, body, account_id ON pull_requests BEGIN
    DELETE FROM search_index WHERE entity_type = 'pull_request' AND entity_id = CAST(old.id AS TEXT);
    INSERT INTO search_index (entity_type, entity_id, account_id, title, body)
    VALUES ('pull_request', CAST(new.id AS TEXT), new.account_id, new.title, COALESCE(new.body, ''));
END;
CREATE TRIGGER pull_requests_search_delete AFTER DELETE ON pull_requests BEGIN
    DELETE FROM search_index WHERE entity_type = 'pull_request' AND entity_id = CAST(old.id AS TEXT);
END;
"#;

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "initial_cache_schema",
        sql: MIGRATION_1_SQL,
    },
    Migration {
        version: 2,
        name: "project_items_and_search_index",
        sql: MIGRATION_2_SQL,
    },
];

pub fn checksum(sql: &str) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in sql.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn schema_migrations_exists(conn: &Connection) -> Result<bool> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'schema_migrations'",
        [],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

pub fn current_version(conn: &Connection) -> Result<u32> {
    if !schema_migrations_exists(conn)? {
        return Ok(0);
    }
    let version: Option<u32> =
        conn.query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })?;
    Ok(version.unwrap_or(0))
}

pub fn validate_applied(conn: &Connection) -> Result<()> {
    if !schema_migrations_exists(conn)? {
        return Ok(());
    }
    let mut statement =
        conn.prepare("SELECT version, checksum FROM schema_migrations ORDER BY version")?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, u32>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (version, stored_checksum) = row?;
        let Some(migration) = MIGRATIONS.iter().find(|item| item.version == version) else {
            return Err(CacheError::UnsupportedSchema {
                found: version,
                supported: LATEST_VERSION,
            });
        };
        if checksum(migration.sql) != stored_checksum {
            return Err(CacheError::MigrationChecksumMismatch { version });
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MigrationOutcome {
    pub from_version: u32,
    pub to_version: u32,
    pub applied: u32,
    pub backup_path: Option<PathBuf>,
}

fn create_migrations_table(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS schema_migrations (
            version INTEGER PRIMARY KEY,
            name TEXT NOT NULL,
            applied_at TEXT NOT NULL,
            checksum TEXT NOT NULL
        );",
    )?;
    Ok(())
}

fn apply_migrations(
    conn: &mut Connection,
    from_version: u32,
    target_version: u32,
    backup_path: Option<&PathBuf>,
) -> Result<u32> {
    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    create_migrations_table(&transaction)?;

    let mut applied = 0;
    for migration in MIGRATIONS
        .iter()
        .filter(|item| item.version > from_version && item.version <= target_version)
    {
        transaction
            .execute_batch(migration.sql)
            .map_err(|error| CacheError::MigrationFailed {
                from: from_version,
                to: migration.version,
                reason: error.to_string(),
                backup_path: backup_path.cloned(),
            })?;
        transaction
            .execute(
                "INSERT INTO schema_migrations (version, name, applied_at, checksum)
                 VALUES (?1, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'), ?3)",
                params![migration.version, migration.name, checksum(migration.sql)],
            )
            .map_err(|error| CacheError::MigrationFailed {
                from: from_version,
                to: migration.version,
                reason: error.to_string(),
                backup_path: backup_path.cloned(),
            })?;
        applied += 1;
    }

    transaction.pragma_update(None, "user_version", i64::from(target_version))?;
    transaction.commit()?;
    Ok(applied)
}

/// Applies migrations up to `target_version` without file backups. Intended for
/// creating older schema fixtures in tests.
#[cfg(test)]
pub(crate) fn migrate_to(conn: &mut Connection, target_version: u32) -> Result<()> {
    create_migrations_table(conn)?;
    apply_migrations(conn, 0, target_version, None)?;
    Ok(())
}

pub fn migrate(conn: &mut Connection, db_path: Option<&Path>) -> Result<MigrationOutcome> {
    let from_version = current_version(conn)?;
    if from_version > LATEST_VERSION {
        return Err(CacheError::UnsupportedSchema {
            found: from_version,
            supported: LATEST_VERSION,
        });
    }
    validate_applied(conn)?;
    if from_version == LATEST_VERSION {
        return Ok(MigrationOutcome {
            from_version,
            to_version: from_version,
            applied: 0,
            backup_path: None,
        });
    }

    let pre_migration_backup = match db_path {
        Some(path)
            if from_version > 0 || path.metadata().map(|meta| meta.len() > 0).unwrap_or(false) =>
        {
            Some(backup::create_backup(conn, path)?)
        }
        _ => None,
    };

    let applied = apply_migrations(
        conn,
        from_version,
        LATEST_VERSION,
        pre_migration_backup.as_ref(),
    )?;

    let final_backup = match db_path {
        Some(path) => Some(backup::create_backup(conn, path)?),
        None => None,
    };

    Ok(MigrationOutcome {
        from_version,
        to_version: LATEST_VERSION,
        applied,
        backup_path: final_backup,
    })
}

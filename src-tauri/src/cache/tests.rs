use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Barrier};
use std::thread;

use rusqlite::Connection;

use super::*;

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TestDirectory {
    path: PathBuf,
}

impl TestDirectory {
    fn new(label: &str) -> Self {
        let unique = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "github-widget-cache-{label}-{}-{unique}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).unwrap();
        Self { path }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TestDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn sample_account() -> Account {
    let mut account = Account::new(42, "octocat");
    account.name = Some("The Octocat".to_string());
    account.avatar_url = Some("https://avatars.example/octocat.png".to_string());
    account.html_url = Some("https://github.com/octocat".to_string());
    account.bio = Some("Local cache owner".to_string());
    account.company = Some("GitHub".to_string());
    account.location = Some("San Francisco".to_string());
    account.public_repos = 8;
    account.followers = 100;
    account.following = 2;
    account
}

fn sample_repository(account_id: i64) -> Repository {
    Repository {
        id: 1001,
        account_id,
        owner_login: "octocat".to_string(),
        name: "cache-engine".to_string(),
        full_name: "octocat/cache-engine".to_string(),
        description: Some("Local SQLite cache experiment".to_string()),
        html_url: "https://github.com/octocat/cache-engine".to_string(),
        private: false,
        fork: false,
        archived: false,
        default_branch: Some("main".to_string()),
        language: Some("Rust".to_string()),
        stargazers_count: 12,
        forks_count: 1,
        open_issues_count: 3,
        pushed_at: Some("2027-01-02T10:00:00Z".to_string()),
        created_at: Some("2026-12-01T10:00:00Z".to_string()),
        updated_at: Some("2027-01-02T10:00:00Z".to_string()),
    }
}

fn sample_project(account_id: i64) -> Project {
    Project {
        id: "PVT_project_1".to_string(),
        account_id,
        number: 1,
        owner_login: "octocat".to_string(),
        owner_type: "User".to_string(),
        title: "Cache roadmap".to_string(),
        description: Some("Personal Projects v2 board".to_string()),
        html_url: Some("https://github.com/users/octocat/projects/1".to_string()),
        state: Some("open".to_string()),
        closed: false,
        is_private: true,
        updated_at: Some("2027-01-03T10:00:00Z".to_string()),
    }
}

fn sample_project_item() -> ProjectItem {
    ProjectItem {
        project_id: "PVT_project_1".to_string(),
        item_type: "issue".to_string(),
        item_id: "9001".to_string(),
        repository_id: Some(1001),
        number: Some(7),
        status: Some("In Progress".to_string()),
        priority: Some(4),
        created_at: Some("2027-01-01T10:00:00Z".to_string()),
        updated_at: Some("2027-01-03T10:00:00Z".to_string()),
    }
}

fn sample_issue(account_id: i64, repository_id: i64) -> Issue {
    Issue {
        id: 9001,
        account_id,
        repository_id,
        number: 7,
        title: "Implement SQLite cache".to_string(),
        body: Some("Store issues locally for offline reads".to_string()),
        state: "open".to_string(),
        state_reason: None,
        html_url: "https://github.com/octocat/cache-engine/issues/7".to_string(),
        author_login: Some("octocat".to_string()),
        assignees_json: "[\"octocat\"]".to_string(),
        labels_json: "[\"backend\"]".to_string(),
        comments_count: 2,
        is_assigned_to_me: true,
        created_at: "2027-01-01T10:00:00Z".to_string(),
        updated_at: "2027-01-03T10:00:00Z".to_string(),
        closed_at: None,
    }
}

fn sample_pull_request(account_id: i64, repository_id: i64) -> PullRequest {
    PullRequest {
        id: 8001,
        account_id,
        repository_id,
        number: 11,
        title: "Cache migrations".to_string(),
        body: Some("Adds transactional migrations".to_string()),
        state: "open".to_string(),
        draft: false,
        merged: false,
        html_url: "https://github.com/octocat/cache-engine/pull/11".to_string(),
        author_login: Some("octocat".to_string()),
        head_ref: Some("feature/cache".to_string()),
        base_ref: Some("main".to_string()),
        requested_reviewers_json: "[]".to_string(),
        labels_json: "[]".to_string(),
        comments_count: 1,
        is_assigned_to_me: true,
        is_review_requested: false,
        created_at: "2027-01-02T10:00:00Z".to_string(),
        updated_at: "2027-01-03T10:00:00Z".to_string(),
        merged_at: None,
        closed_at: None,
    }
}

fn sample_snapshot(account_id: i64) -> CacheSnapshot {
    let mut account = sample_account();
    account.id = account_id;
    let repository = sample_repository(account_id);
    let project = sample_project(account_id);
    let mut issue = sample_issue(account_id, repository.id);
    issue.title = "Implement SQLite cache".to_string();
    let pull_request = sample_pull_request(account_id, repository.id);
    CacheSnapshot {
        account,
        repositories: vec![repository],
        projects: vec![project],
        project_items: vec![sample_project_item()],
        issues: vec![issue],
        pull_requests: vec![pull_request],
        activity_snapshots: vec![ActivitySnapshot {
            account_id,
            day: "2027-01-01".to_string(),
            contribution_count: 4,
            level: 2,
        }],
        activity_events: vec![ActivityEvent {
            id: "event-1".to_string(),
            account_id,
            event_type: "PushEvent".to_string(),
            actor_login: Some("octocat".to_string()),
            repository_id: Some(1001),
            repository_name: Some("octocat/cache-engine".to_string()),
            title: Some("Pushed a commit".to_string()),
            html_url: Some("https://github.com/octocat/cache-engine".to_string()),
            occurred_at: "2027-01-03T10:00:00Z".to_string(),
            payload_json: Some("{}".to_string()),
        }],
    }
}

fn create_v1_database(path: &Path) {
    let mut conn = Connection::open(path).unwrap();
    migrations::migrate_to(&mut conn, 1).unwrap();
    conn.execute_batch(
        "INSERT INTO accounts (id, username, name)
         VALUES (42, 'octocat', 'The Octocat');
         INSERT INTO repositories (
            id, account_id, owner_login, name, full_name, html_url, updated_at
         ) VALUES (
            1001, 42, 'octocat', 'cache-engine', 'octocat/cache-engine',
            'https://github.com/octocat/cache-engine', '2027-01-02T10:00:00Z'
         );
         INSERT INTO issues (
            id, account_id, repository_id, number, title, body, state, html_url,
            created_at, updated_at
         ) VALUES (
            9001, 42, 1001, 7, 'Legacy cached issue', 'Preserved across migration',
            'open', 'https://github.com/octocat/cache-engine/issues/7',
            '2027-01-01T10:00:00Z', '2027-01-03T10:00:00Z'
         );",
    )
    .unwrap();
}

#[test]
fn fresh_cache_migrates_to_latest_schema_without_secret_columns() {
    let cache = Cache::open_in_memory().unwrap();
    assert_eq!(cache.schema_version(), LATEST_VERSION);
    assert_eq!(cache.schema_version(), 2);
    assert!(!cache.recovered_from_backup());
    assert!(cache.path().is_none());

    let conn = cache.connection();
    let version: u32 = conn
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, LATEST_VERSION);
    let user_version: u32 = conn
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(user_version, LATEST_VERSION);

    for table in [
        "accounts",
        "repositories",
        "projects",
        "project_items",
        "issues",
        "pull_requests",
        "activity_snapshots",
        "activity_events",
        "sync_metadata",
        "search_index",
    ] {
        let count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type IN ('table', 'view') AND name = ?1",
                params![table],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(count, 1, "missing table {table}");
    }

    let mut statement = conn
        .prepare("SELECT name FROM pragma_table_info('accounts')")
        .unwrap();
    let columns: Vec<String> = statement
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<rusqlite::Result<Vec<_>>>()
        .unwrap();
    for column in &columns {
        let lower = column.to_lowercase();
        assert!(
            !lower.contains("token") && !lower.contains("secret") && !lower.contains("password"),
            "cache schema must not hold credentials: {column}"
        );
    }
}

#[test]
fn crud_round_trips_all_cached_entities() {
    let cache = Cache::open_in_memory().unwrap();
    let account = sample_account();
    cache.upsert_account(&account).unwrap();
    assert_eq!(cache.get_account(42).unwrap(), Some(account.clone()));
    assert_eq!(cache.list_accounts().unwrap(), vec![account.clone()]);

    let mut updated_account = account.clone();
    updated_account.followers = 101;
    cache.upsert_account(&updated_account).unwrap();
    assert_eq!(
        cache.get_account(42).unwrap(),
        Some(updated_account.clone())
    );

    let mut repository = sample_repository(42);
    cache.upsert_repository(&repository).unwrap();
    assert_eq!(
        cache.get_repository(1001).unwrap(),
        Some(repository.clone())
    );
    repository.description = Some("Updated description".to_string());
    cache.upsert_repository(&repository).unwrap();
    assert_eq!(
        cache.get_repository(1001).unwrap().unwrap().description,
        Some("Updated description".to_string())
    );
    assert_eq!(
        cache.list_repositories(42).unwrap(),
        vec![repository.clone()]
    );

    let project = sample_project(42);
    cache.upsert_project(&project).unwrap();
    assert_eq!(
        cache.get_project("PVT_project_1").unwrap(),
        Some(project.clone())
    );
    assert_eq!(cache.list_projects(42).unwrap(), vec![project.clone()]);

    let item = sample_project_item();
    cache.upsert_project_item(&item).unwrap();
    assert_eq!(
        cache.list_project_items("PVT_project_1").unwrap(),
        vec![item.clone()]
    );

    let mut issue = sample_issue(42, 1001);
    cache.upsert_issue(&issue).unwrap();
    assert_eq!(cache.get_issue(9001).unwrap(), Some(issue.clone()));
    issue.state = "closed".to_string();
    cache.upsert_issue(&issue).unwrap();
    assert_eq!(cache.get_issue(9001).unwrap().unwrap().state, "closed");
    assert_eq!(cache.list_issues(42).unwrap(), vec![issue.clone()]);

    let mut pull_request = sample_pull_request(42, 1001);
    cache.upsert_pull_request(&pull_request).unwrap();
    assert_eq!(
        cache.get_pull_request(8001).unwrap(),
        Some(pull_request.clone())
    );
    pull_request.merged = true;
    pull_request.state = "closed".to_string();
    cache.upsert_pull_request(&pull_request).unwrap();
    assert!(cache.get_pull_request(8001).unwrap().unwrap().merged);
    assert_eq!(
        cache.list_pull_requests(42).unwrap(),
        vec![pull_request.clone()]
    );

    let snapshot = ActivitySnapshot {
        account_id: 42,
        day: "2027-01-01".to_string(),
        contribution_count: 4,
        level: 2,
    };
    cache.upsert_activity_snapshot(&snapshot).unwrap();
    assert_eq!(cache.list_activity_snapshots(42).unwrap(), vec![snapshot]);

    let event = ActivityEvent {
        id: "event-1".to_string(),
        account_id: 42,
        event_type: "PushEvent".to_string(),
        actor_login: Some("octocat".to_string()),
        repository_id: Some(1001),
        repository_name: Some("octocat/cache-engine".to_string()),
        title: Some("Pushed a commit".to_string()),
        html_url: None,
        occurred_at: "2027-01-03T10:00:00Z".to_string(),
        payload_json: Some("{}".to_string()),
    };
    cache.upsert_activity_event(&event).unwrap();
    assert_eq!(cache.list_activity_events(42, 10).unwrap(), vec![event]);

    cache
        .record_sync_success(
            42,
            "repositories",
            "2027-01-03T10:00:00Z",
            Some("etag-1"),
            Some("cursor-1"),
            1,
        )
        .unwrap();
    let metadata = cache
        .get_sync_metadata(42, "repositories")
        .unwrap()
        .unwrap();
    assert_eq!(metadata.status, "ok");
    assert_eq!(metadata.etag.as_deref(), Some("etag-1"));
    assert_eq!(metadata.items_synced, 1);
    assert_eq!(cache.list_sync_metadata(42).unwrap().len(), 1);

    assert!(cache.delete_issue(9001).unwrap());
    assert!(!cache.delete_issue(9001).unwrap());
    assert!(cache
        .delete_project_item("PVT_project_1", "issue", "9001")
        .unwrap());
    assert!(!cache
        .delete_project_item("PVT_project_1", "issue", "9001")
        .unwrap());
    assert!(cache.delete_pull_request(8001).unwrap());
    assert!(!cache.delete_pull_request(8001).unwrap());
    assert!(cache.delete_project("PVT_project_1").unwrap());
    assert!(!cache.delete_project("PVT_project_1").unwrap());

    cache.upsert_issue(&sample_issue(42, 1001)).unwrap();
    assert!(cache.delete_repository(1001).unwrap());
    assert!(cache.list_issues(42).unwrap().is_empty());
    assert!(cache
        .list_project_items("PVT_project_1")
        .unwrap()
        .is_empty());

    assert!(cache.delete_account(42).unwrap());
    assert!(!cache.delete_account(42).unwrap());
    assert!(cache.get_account(42).unwrap().is_none());
    assert!(cache.list_repositories(42).unwrap().is_empty());
    assert!(cache.list_projects(42).unwrap().is_empty());
    assert!(cache.list_sync_metadata(42).unwrap().is_empty());
}

#[test]
fn previous_version_database_migrates_and_preserves_data() {
    let directory = TestDirectory::new("previous-version");
    let path = directory.file("cache.sqlite3");
    create_v1_database(&path);

    let cache = Cache::open(&path).unwrap();
    assert_eq!(cache.schema_version(), LATEST_VERSION);
    assert!(!cache.recovered_from_backup());

    let snapshot = cache.read_snapshot(None).unwrap();
    let account = snapshot.account.expect("account survives migration");
    assert_eq!(account.id, 42);
    assert_eq!(snapshot.repositories.len(), 1);
    assert_eq!(snapshot.issues.len(), 1);
    assert_eq!(snapshot.issues[0].title, "Legacy cached issue");

    let hits = cache.search(42, "legacy", 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].entity_type, "issue");
    assert_eq!(hits[0].title, "Legacy cached issue");

    let mut project = sample_project(42);
    project.id = "PVT_new".to_string();
    project.number = 2;
    cache.upsert_project(&project).unwrap();
    cache
        .upsert_project_item(&ProjectItem {
            project_id: "PVT_new".to_string(),
            ..sample_project_item()
        })
        .unwrap();
    assert_eq!(cache.list_project_items("PVT_new").unwrap().len(), 1);
    assert!(backup_path(&path).exists());
}

fn create_conflicting_v1_database(path: &Path) {
    create_v1_database(path);
    let conn = Connection::open(path).unwrap();
    conn.execute_batch("CREATE TABLE project_items (broken TEXT NOT NULL);")
        .unwrap();
}

#[test]
fn failed_migration_keeps_original_file_and_leaves_a_valid_backup() {
    let directory = TestDirectory::new("migration-failure");
    let path = directory.file("cache.sqlite3");
    create_conflicting_v1_database(&path);

    let error = match Cache::open(&path) {
        Ok(_) => panic!("migration should fail because project_items already exists"),
        Err(error) => error,
    };
    let CacheError::MigrationFailed {
        from,
        to,
        backup_path: Some(backup),
        ..
    } = &error
    else {
        panic!("unexpected error: {error:?}");
    };
    assert_eq!((*from, *to), (1, 2));
    assert!(
        backup.exists(),
        "backup must be kept after migration failure"
    );
    assert!(backup::backup_is_valid(backup));

    let original = Connection::open(&path).unwrap();
    let version: u32 = original
        .query_row("SELECT MAX(version) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(version, 1);
    let issue_title: String = original
        .query_row("SELECT title FROM issues WHERE id = 9001", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(issue_title, "Legacy cached issue");
    let conflicting: i64 = original
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'project_items'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        conflicting, 1,
        "failed migration must not alter original schema"
    );
    drop(original);

    let backup_conn = Connection::open(backup).unwrap();
    let backup_issue: String = backup_conn
        .query_row("SELECT title FROM issues WHERE id = 9001", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(backup_issue, "Legacy cached issue");
    drop(backup_conn);

    // Fixing the conflicting object allows the same original file to migrate.
    let conn = Connection::open(&path).unwrap();
    conn.execute_batch("DROP TABLE project_items;").unwrap();
    drop(conn);
    let cache = Cache::open(&path).unwrap();
    assert_eq!(cache.schema_version(), LATEST_VERSION);
    assert_eq!(cache.read_snapshot(None).unwrap().issues.len(), 1);
}

#[test]
fn replace_snapshot_is_transactional_and_rolls_back_on_error() {
    let cache = Cache::open_in_memory().unwrap();
    let snapshot = sample_snapshot(42);
    cache.replace_snapshot(&snapshot).unwrap();
    cache
        .record_sync_success(42, "issues", "2027-01-03T10:00:00Z", None, None, 1)
        .unwrap();

    let before = cache.read_snapshot(Some(42)).unwrap();
    assert_eq!(before.issues.len(), 1);
    assert_eq!(before.pull_requests.len(), 1);
    assert_eq!(before.project_items.len(), 1);
    assert_eq!(before.activity_events.len(), 1);

    let mut duplicate_number = sample_snapshot(42);
    let mut conflicting_issue = sample_issue(42, 1001);
    conflicting_issue.id = 9002;
    conflicting_issue.title = "Should never be committed".to_string();
    duplicate_number.issues.push(conflicting_issue);
    let error = cache.replace_snapshot(&duplicate_number).unwrap_err();
    assert!(
        matches!(error, CacheError::Sqlite(_)),
        "unexpected error: {error:?}"
    );

    let after = cache.read_snapshot(Some(42)).unwrap();
    assert_eq!(after.issues[0].title, "Implement SQLite cache");
    assert_eq!(after.pull_requests.len(), 1);
    assert_eq!(after.project_items.len(), 1);
    assert_eq!(after.activity_events.len(), 1);
    assert_eq!(after.sync_metadata.len(), 1);

    let mut missing_repository = sample_snapshot(42);
    missing_repository.repositories.clear();
    let error = cache.replace_snapshot(&missing_repository).unwrap_err();
    assert!(matches!(error, CacheError::InvalidData(_)));

    let mismatched = CacheSnapshot {
        account: {
            let mut account = sample_account();
            account.id = 99;
            account.username = "other".to_string();
            account
        },
        repositories: vec![sample_repository(42)],
        ..sample_snapshot(42)
    };
    let error = cache.replace_snapshot(&mismatched).unwrap_err();
    assert!(matches!(error, CacheError::InvalidData(_)));
}

#[test]
fn replace_snapshot_prunes_rows_absent_from_the_new_sync_set() {
    let cache = Cache::open_in_memory().unwrap();
    let first = sample_snapshot(42);
    cache.replace_snapshot(&first).unwrap();

    let mut second = first.clone();
    second.issues.clear();
    second.pull_requests.clear();
    second.project_items.clear();
    second.activity_events.clear();
    second.repositories[0].name = "cache-engine-renamed".to_string();
    second.repositories[0].full_name = "octocat/cache-engine-renamed".to_string();
    cache.replace_snapshot(&second).unwrap();

    let snapshot = cache.read_snapshot(Some(42)).unwrap();
    assert_eq!(snapshot.issues.len(), 0);
    assert_eq!(snapshot.pull_requests.len(), 0);
    assert_eq!(snapshot.project_items.len(), 0);
    assert_eq!(snapshot.activity_events.len(), 0);
    assert_eq!(snapshot.repositories[0].name, "cache-engine-renamed");
    assert!(cache.search(42, "Implement", 10).unwrap().is_empty());
    assert_eq!(
        cache
            .search(42, "renamed", 10)
            .unwrap()
            .first()
            .map(|hit| hit.entity_type.as_str()),
        Some("repository")
    );
}

#[test]
fn sync_failure_preserves_cached_rows_and_last_success_metadata() {
    let cache = Cache::open_in_memory().unwrap();
    cache.replace_snapshot(&sample_snapshot(42)).unwrap();
    cache
        .record_sync_success(
            42,
            "repositories",
            "2027-01-03T10:00:00Z",
            Some("etag-1"),
            Some("cursor-1"),
            1,
        )
        .unwrap();
    cache
        .record_sync_failure(42, "repositories", "2027-01-03T10:05:00Z", "rate limited")
        .unwrap();

    let metadata = cache
        .get_sync_metadata(42, "repositories")
        .unwrap()
        .unwrap();
    assert_eq!(metadata.status, "error");
    assert_eq!(metadata.last_error.as_deref(), Some("rate limited"));
    assert_eq!(
        metadata.last_attempted_at.as_deref(),
        Some("2027-01-03T10:05:00Z")
    );
    assert_eq!(
        metadata.last_succeeded_at.as_deref(),
        Some("2027-01-03T10:00:00Z")
    );
    assert_eq!(metadata.etag.as_deref(), Some("etag-1"));
    assert_eq!(metadata.cursor.as_deref(), Some("cursor-1"));
    assert_eq!(metadata.items_synced, 1);
    assert_eq!(cache.read_snapshot(Some(42)).unwrap().issues.len(), 1);

    cache
        .record_sync_success(42, "repositories", "2027-01-03T10:10:00Z", None, None, 2)
        .unwrap();
    let metadata = cache
        .get_sync_metadata(42, "repositories")
        .unwrap()
        .unwrap();
    assert_eq!(metadata.status, "ok");
    assert!(metadata.last_error.is_none());
    assert_eq!(
        metadata.last_succeeded_at.as_deref(),
        Some("2027-01-03T10:10:00Z")
    );
    assert_eq!(metadata.items_synced, 2);
}

#[test]
fn activity_pruning_removes_only_entries_before_cutoff() {
    let cache = Cache::open_in_memory().unwrap();
    cache.upsert_account(&sample_account()).unwrap();
    for (day, count) in [("2027-01-01", 1), ("2027-02-01", 2), ("2027-03-01", 3)] {
        cache
            .upsert_activity_snapshot(&ActivitySnapshot {
                account_id: 42,
                day: day.to_string(),
                contribution_count: count,
                level: 1,
            })
            .unwrap();
        cache
            .upsert_activity_event(&ActivityEvent {
                id: format!("event-{day}"),
                account_id: 42,
                event_type: "PushEvent".to_string(),
                actor_login: Some("octocat".to_string()),
                repository_id: None,
                repository_name: Some("octocat/cache-engine".to_string()),
                title: Some("Pushed".to_string()),
                html_url: None,
                occurred_at: format!("{day}T12:00:00Z"),
                payload_json: None,
            })
            .unwrap();
    }

    let removed = cache.prune_activity_before(42, "2027-02-01").unwrap();
    assert_eq!(removed, 2);
    let snapshots = cache.list_activity_snapshots(42).unwrap();
    assert_eq!(
        snapshots
            .iter()
            .map(|item| item.day.as_str())
            .collect::<Vec<_>>(),
        vec!["2027-02-01", "2027-03-01"]
    );
    let events = cache.list_activity_events(42, 10).unwrap();
    assert_eq!(
        events
            .iter()
            .map(|item| item.id.as_str())
            .collect::<Vec<_>>(),
        vec!["event-2027-03-01", "event-2027-02-01"]
    );
}

#[test]
fn search_index_tracks_inserts_updates_and_deletes() {
    let cache = Cache::open_in_memory().unwrap();
    cache.replace_snapshot(&sample_snapshot(42)).unwrap();

    let hits = cache.search(42, "cache", 10).unwrap();
    let hit_types: Vec<&str> = hits.iter().map(|hit| hit.entity_type.as_str()).collect();
    assert!(hit_types.contains(&"repository"), "hits: {hits:?}");
    assert!(hit_types.contains(&"project"), "hits: {hits:?}");
    assert!(hit_types.contains(&"issue"), "hits: {hits:?}");
    assert!(hit_types.contains(&"pull_request"), "hits: {hits:?}");
    assert!(hits
        .iter()
        .all(|hit| hit.title.to_lowercase().contains("cache")));
    assert!(cache.search(42, "   ", 10).unwrap().is_empty());
    assert!(cache.search(999, "cache", 10).unwrap().is_empty());

    let mut issue = sample_issue(42, 1001);
    issue.title = "Unrelated title".to_string();
    issue.body = Some("No matching token here".to_string());
    cache.upsert_issue(&issue).unwrap();
    assert!(cache.search(42, "Implement", 10).unwrap().is_empty());
    assert!(cache.search(42, "offline", 10).unwrap().is_empty());

    cache.delete_issue(9001).unwrap();
    assert!(cache.search(42, "Unrelated", 10).unwrap().is_empty());

    assert!(cache.delete_repository(1001).unwrap());
    let hits = cache.search(42, "cache", 10).unwrap();
    assert!(hits.iter().all(|hit| hit.entity_type != "repository"));
}

#[test]
fn corrupt_database_is_moved_aside_and_restored_from_backup() {
    let directory = TestDirectory::new("corruption");
    let path = directory.file("cache.sqlite3");

    {
        let cache = Cache::open(&path).unwrap();
        cache.replace_snapshot(&sample_snapshot(42)).unwrap();
        let backup = cache.refresh_backup().unwrap().unwrap();
        assert!(backup.exists());
        assert!(backup::backup_is_valid(&backup));
    }

    for sidecar in ["-wal", "-shm"] {
        let _ = fs::remove_file(backup::with_suffix(&path, sidecar));
    }
    fs::write(&path, b"this is not a sqlite database").unwrap();

    let cache = Cache::open(&path).unwrap();
    assert_eq!(cache.schema_version(), LATEST_VERSION);
    assert!(cache.recovered_from_backup());
    let snapshot = cache.read_snapshot(Some(42)).unwrap();
    assert_eq!(snapshot.account.unwrap().username, "octocat");
    assert_eq!(snapshot.issues.len(), 1);
    assert_eq!(snapshot.issues[0].title, "Implement SQLite cache");

    let corrupt_files: Vec<PathBuf> = fs::read_dir(&directory.path)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|entry| {
            entry
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.contains(".corrupt-"))
        })
        .collect();
    assert_eq!(
        corrupt_files.len(),
        1,
        "corrupt file must be preserved aside"
    );
}

#[test]
fn corrupt_database_without_backup_is_reported_and_left_in_place() {
    let directory = TestDirectory::new("corruption-no-backup");
    let path = directory.file("cache.sqlite3");
    let garbage = b"not a database and no backup exists";
    fs::write(&path, garbage).unwrap();

    let error = Cache::open(&path).unwrap_err();
    assert!(
        matches!(error, CacheError::Corrupt { .. }),
        "unexpected error: {error:?}"
    );
    assert_eq!(fs::read(&path).unwrap(), garbage);
}

#[test]
fn concurrent_readers_observe_complete_snapshots_during_writes() {
    let cache = Arc::new(Cache::open_in_memory().unwrap());
    let snapshot_a = sample_snapshot(42);
    cache.replace_snapshot(&snapshot_a).unwrap();

    let snapshot_b = {
        let mut snapshot = sample_snapshot(42);
        snapshot.repositories[0].name = "batch-b".to_string();
        snapshot.repositories[0].full_name = "octocat/batch-b".to_string();
        snapshot.issues.clear();
        for index in 0..5 {
            let mut issue = sample_issue(42, 1001);
            issue.id = 10_000 + index;
            issue.number = 100 + index;
            issue.title = "batch-b".to_string();
            snapshot.issues.push(issue);
        }
        snapshot
    };

    let barrier = Arc::new(Barrier::new(5));
    let mut readers = Vec::new();
    for _ in 0..4 {
        let cache = Arc::clone(&cache);
        let barrier = Arc::clone(&barrier);
        readers.push(thread::spawn(move || {
            barrier.wait();
            for _ in 0..100 {
                let snapshot = cache.read_snapshot(Some(42)).unwrap();
                let issues = snapshot.issues;
                match issues.len() {
                    1 => assert_eq!(issues[0].title, "Implement SQLite cache"),
                    5 => assert!(
                        issues.iter().all(|issue| issue.title == "batch-b"),
                        "snapshot mixed issue titles: {issues:?}"
                    ),
                    other => panic!("unexpected issue count: {other}"),
                }
            }
        }));
    }

    let writer = {
        let cache = Arc::clone(&cache);
        let barrier = Arc::clone(&barrier);
        let snapshot_a = snapshot_a.clone();
        let snapshot_b = snapshot_b.clone();
        thread::spawn(move || {
            barrier.wait();
            for round in 0..50 {
                if round % 2 == 0 {
                    cache.replace_snapshot(&snapshot_b).unwrap();
                } else {
                    cache.replace_snapshot(&snapshot_a).unwrap();
                }
            }
        })
    };

    writer.join().unwrap();
    for reader in readers {
        reader.join().unwrap();
    }

    let final_snapshot = cache.read_snapshot(Some(42)).unwrap();
    assert!(final_snapshot.issues.len() == 1 || final_snapshot.issues.len() == 5);
}

#[test]
fn restore_backup_restores_a_verified_backup_over_a_damaged_file() {
    let directory = TestDirectory::new("manual-restore");
    let path = directory.file("cache.sqlite3");
    {
        let cache = Cache::open(&path).unwrap();
        cache.replace_snapshot(&sample_snapshot(42)).unwrap();
        cache.refresh_backup().unwrap();
    }
    fs::write(&path, b"damaged").unwrap();
    assert!(Cache::restore_backup(&path).is_ok());
    let cache = Cache::open(&path).unwrap();
    assert_eq!(cache.read_snapshot(Some(42)).unwrap().issues.len(), 1);
}

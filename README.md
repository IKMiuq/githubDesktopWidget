# githubDesktopWidget
A crossplatform widget for monitoring github activity.

## Documentation

- [MVP Product Requirements Document (PRD)](docs/PRD.md) — unified product requirements, MVP scope, acceptance criteria, GitHub API/OS constraints, security, and deferred features.

## Current state (task #9 skeleton + task #15 cache)

This branch contains the minimal desktop shell only: Tauri 2 + Rust backend,
Svelte 5 + TypeScript + Vite frontend, the main window, three tabs
(Activity / Tasks / Profile), empty states and typed IPC with explicit error
handling. It also contains the local SQLite cache layer with versioned schema
migrations, transactional snapshot writes, backup/recovery and a local
`get_cache_snapshot` IPC command that reads cached data without network access.
GitHub integration is intentionally not implemented yet; the
**Connect GitHub** action calls a stub backend command that returns the typed
`not_implemented` error and the UI shows an explicit message.

Task #11 adds versioned, physically separate persistence for the persistent
settings (`config.json`) and UI State (`ui-state.json`) with migrations, safe
defaults, atomic writes and unit tests.

The product scope is defined by the MVP PRD (task #4) and the architecture ADR
(task #5, not merged into this branch yet). The shell follows the PRD main
stack candidate and the approved window constraints: 420×640 default size,
360×480 logical px minimum, system frame, no always-on-top and no custom close
button.

## Prerequisites

- Node.js 24+ and npm
- Rust stable toolchain (1.77.2+)
- Tauri 2 platform prerequisites for your OS

## Commands

```sh
npm install          # install frontend dependencies
npm run dev          # Vite dev server on http://127.0.0.1:1420
npm run tauri dev    # run the desktop shell in development
npm run check        # svelte-check + TypeScript diagnostics
npm test             # Vitest unit/component tests
npm run build        # production frontend build
npm run tauri build  # desktop bundle build
npm run smoke        # build debug binary, launch it and verify graceful exit
```

Rust checks (run from the repository root):

```sh
cargo fmt --manifest-path src-tauri/Cargo.toml --all -- --check
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --lib
```

On Linux CI the smoke launch runs under `xvfb-run`. Setting
`GITHUB_WIDGET_SMOKE_EXIT_MS` (for example `1500`) makes the app close itself
gracefully after the given number of milliseconds; this exists only for launch
checks and has no UI effect.

## IPC contract

The Rust backend exposes typed commands through Tauri's IPC bridge:

| Command | Result | Notes |
| --- | --- | --- |
| `get_app_status` | `AppStatus` (`backendVersion`, `shuttingDown`, `backgroundWorkerRunning`, `heartbeat`) | Used on startup to verify the backend and show status/errors. |
| `connect_github` | `Result<ConnectionState, CommandError>` | Stub in this task; always returns `{ code: "not_implemented", message: ... }`. |
| `get_cache_snapshot` | `Result<CacheReadSnapshot, CommandError>` | Reads the latest cached account snapshot from local SQLite only; never performs network requests. |
| `get_config` | `AppConfig` | Loads `config.json`; migrates older files and falls back to safe defaults when missing or corrupted. |
| `save_config` | `Result<AppConfig, CommandError>` | Normalizes and atomically writes the versioned persistent settings. |
| `get_ui_state` | `UiState` | Loads `ui-state.json` independently from the persistent settings and cache. |
| `save_ui_state` | `Result<UiState, CommandError>` | Normalizes and atomically writes the versioned UI State. |

Errors travel as `{ code, message }` and are normalized to `IpcError` in
`src/lib/ipc.ts`; the UI surfaces them as explicit `role="alert"` messages.
Window close and app exit stop and join the background worker via
`AppState::shutdown()`.

## Local cache

The cache is a separate SQLite database at `<app cache dir>/cache.sqlite3`
(`app_cache_dir()` from Tauri) and is intentionally kept apart from settings
and secrets. It contains no token, password or secret columns.

Schema migrations live in `src-tauri/src/cache/migrations.rs`:

1. Baseline tables for accounts, repositories, projects, issues, pull requests,
   activity snapshots/events and sync metadata, plus list/sort indexes.
2. `project_items` for Projects v2 membership and an FTS5 search index with
   triggers for repositories, projects, issues and pull requests.

Migration and data policies:

- Pending migrations run inside one transaction. Before touching an existing
  file the backend creates `<database>.backup` with `VACUUM INTO`; if a
  migration fails, the transaction rolls back, the original file stays in place
  and the backup remains available. Applied migration checksums are verified
  on open.
- On open, `PRAGMA quick_check` validates the database. If it reports
  corruption and a valid backup exists, the corrupt file is preserved as
  `<database>.corrupt-<timestamp>` and the backup is restored automatically.
- `Cache::replace_snapshot` replaces all synchronized collections for an
  account in one immediate transaction: rows absent from the new snapshot are
  deleted, and a mid-write failure rolls back to the previous complete cache.
- A failed sync records `status = "error"` and `last_error` in
  `sync_metadata` while keeping cached rows, `last_succeeded_at`, ETag and
  cursor intact. The UI can use `last_succeeded_at` to mark stale data without
  blocking on the network.
- `Cache::prune_activity_before(account_id, cutoff)` removes activity
  snapshots/events older than the retention cutoff; deleting an account
  cascades all of its cached data.
- `Cache::refresh_backup` can checkpoint the current database to
  `<database>.backup` after successful syncs; `Cache::restore_backup` restores
  a verified backup manually.

Cache reads are exposed through `Cache::read_snapshot` and the
`get_cache_snapshot` Tauri command. On startup the shell requests the snapshot
through typed IPC and shows an offline cache summary in the footer; no network
call is involved.
## Settings and UI State storage

Storage lives in the Tauri application config directory as two separate JSON
files:

- `config.json` — persistent settings: `version`, `theme` (`system`/`light`/`dark`),
  `language` (`en`/`ru`), `refreshIntervals` (activity/tasks/repositories/
  notifications, seconds), `opacity` (0.0–1.0), `scale` (0.5–2.0), `autostart`
  and `notificationCategories` (mentions/assignments/reviewRequests).
- `ui-state.json` — UI State: `version`, `window` (`x`, `y`, `width`, `height`),
  `selectedTab`, `expandedProjects` and `sort` (`field`, `direction`).

The cache directory is kept separate and is never touched by settings or UI
State loaders. Both files are versioned (current version `1`); missing or
unversioned/version `0` legacy configs are migrated on read, missing fields use
safe defaults, and corrupt or unsupported files fall back to defaults without
affecting the other file or the cache. Saves are atomic (temporary file plus
rename) and always write the current version. Neither schema contains token or
secret fields; unknown legacy token fields are dropped when a file is loaded and
rewritten.

## Structure

```text
src/                       Svelte + TypeScript frontend
  lib/components/          Tab navigation and empty state primitives
  lib/screens/             Activity / Tasks / Profile empty screens
  lib/i18n.ts              EN/RU UI resources (default EN)
  lib/ipc.ts               Typed IPC wrappers and error normalization
src-tauri/                 Rust backend and Tauri 2 configuration
  src/cache/               SQLite cache, migrations, backup/recovery, tests
  src/storage/             Versioned config and UI State persistence + migrations
scripts/smoke-launch.sh    Local/CI launch smoke check
.github/workflows/         Tauri skeleton CI checks
```

## Scope boundaries

- No GitHub API calls, authentication, Device Flow or notifications.
- No settings or secret storage in the cache database; task #11/#12 own those
  stores.
- No settings window, theme toggle, notification centre or custom window
  lifecycle work from tasks #10/#11/#13/#21/#22.
- Settings and UI State persistence is implemented in the backend; no settings
  window, theme toggle, notification centre or custom window lifecycle work
  from tasks #10/#13/#21/#22.
- The localization dictionary is ready for EN/RU, but the language switch is
  part of task #24.

## Правила работы

- [AGENTS.md](AGENTS.md) — обязательные правила для ИИ-агентов: границы задачи, архитектура,
  стиль, тесты, запрет секретов и PR-workflow.
- [CONTRIBUTING.md](CONTRIBUTING.md) — соглашения по веткам, коммитам, именованию, ролям и
  жизненному циклу задачи.
- [Шаблон Pull Request](.github/PULL_REQUEST_TEMPLATE.md) — тестовые доказательства и описание
  рисков обязательны.
- [Шаблоны Issue](.github/ISSUE_TEMPLATE/) — задача/изменение и отчёт о дефекте.

## Быстрый старт для новой задачи

1. Прочитайте описание задачи, её объём и критерии приёмки в трекере задач (Vikunja) и
   связанные документы в `docs/`. Не начинайте работу без понятных критериев приёмки.
2. Создайте ветку от `origin/dev` по соглашению `<номер-задачи>-<краткий-слаг>`, например
   `git fetch origin && git checkout -b 7-repo-rules origin/dev`.
3. Внесите минимальные изменения в рамках задачи, не затрагивая чужие файлы и PRD.
4. Выполните доступные проверки и соберите воспроизводимые доказательства (команды/результаты
   или ручные сценарии, включая проверку на чистом клоне для документации).
5. Сделайте коммит в формате Conventional Commits, отправьте ветку и откройте PR в `dev` по
   шаблону. Укажите задачу, критерии приёмки, тестовые доказательства и риски.
6. Обновите статус задачи в трекере и приложите ссылку на PR/коммит. Задача не считается
   принятой до независимого Code Review, QA (если применимо) и решения координатора/владельца.

## Local CI checks

GitHub Actions runs the workflow in `.github/workflows/ci.yml` for pull requests and pushes to
`dev` and `main`. The same checks can be reproduced locally from the repository root:

```sh
./scripts/ci/run-local.sh
```

The individual checks are:

- `./scripts/ci/check-foundation.sh` — repository baseline: README presence, whitespace and
  conflict markers in changes, tracked-file secret scan, workflow YAML syntax, and shell script
  syntax.
- `./scripts/ci/check-rust.sh` — runs `cargo fmt --check`, `cargo clippy ... -D warnings`, and
  `cargo test` when a `Cargo.toml` is present.
- `./scripts/ci/check-frontend.sh` — performs a frozen dependency install and runs available
  `lint`, `typecheck` (or `check`), and `test` scripts when a `package.json` and lockfile are
  present.

Requirements: `bash`, `git`, and Ruby (for workflow YAML validation), plus Rust and/or Node.js only
when the corresponding manifests exist. Stack-specific jobs and dependency audits activate
automatically once their manifests or lockfiles are added. CI uses read-only permissions and no
secrets are required or printed in logs.

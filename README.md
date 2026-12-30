# githubDesktopWidget
A crossplatform widget for monitoring github activity.

## Documentation

- [MVP Product Requirements Document (PRD)](docs/PRD.md) — unified product requirements, MVP scope, acceptance criteria, GitHub API/OS constraints, security, and deferred features.

## Current state

This branch contains the minimal desktop shell only: Tauri 2 + Rust backend,
Svelte 5 + TypeScript + Vite frontend, the main window, three tabs
(Activity / Tasks / Profile), empty states and typed IPC with explicit error
handling. GitHub integration is intentionally not implemented yet; the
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
| `get_config` | `AppConfig` | Loads `config.json`; migrates older files and falls back to safe defaults when missing or corrupted. |
| `save_config` | `Result<AppConfig, CommandError>` | Normalizes and atomically writes the versioned persistent settings. |
| `get_ui_state` | `UiState` | Loads `ui-state.json` independently from the persistent settings and cache. |
| `save_ui_state` | `Result<UiState, CommandError>` | Normalizes and atomically writes the versioned UI State. |

Errors travel as `{ code, message }` and are normalized to `IpcError` in
`src/lib/ipc.ts`; the UI surfaces them as explicit `role="alert"` messages.
Window close and app exit stop and join the background worker via
`AppState::shutdown()`.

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
  src/storage/             Versioned config and UI State persistence + migrations
scripts/smoke-launch.sh    Local/CI launch smoke check
.github/workflows/         Tauri skeleton CI checks
```

## Scope boundaries

- No GitHub API calls, authentication, Device Flow or notifications.
- Settings and UI State persistence is implemented in the backend; no settings
  window, theme toggle, notification centre or custom window lifecycle work
  from tasks #10/#13/#21/#22.
- The localization dictionary is ready for EN/RU, but the language switch is
  part of task #24.

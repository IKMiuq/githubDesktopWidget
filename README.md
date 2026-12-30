# githubDesktopWidget

A crossplatform widget for monitoring github activity.

## Current state (task #9 skeleton)

This branch contains the minimal desktop shell only: Tauri 2 + Rust backend,
Svelte 5 + TypeScript + Vite frontend, the main window, three tabs
(Activity / Tasks / Profile), empty states and typed IPC with explicit error
handling. GitHub integration is intentionally not implemented yet; the
**Connect GitHub** action calls a stub backend command that returns the typed
`not_implemented` error and the UI shows an explicit message.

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

The Rust backend exposes two typed commands through Tauri's IPC bridge:

| Command | Result | Notes |
| --- | --- | --- |
| `get_app_status` | `AppStatus` (`backendVersion`, `shuttingDown`, `backgroundWorkerRunning`, `heartbeat`) | Used on startup to verify the backend and show status/errors. |
| `connect_github` | `Result<ConnectionState, CommandError>` | Stub in this task; always returns `{ code: "not_implemented", message: ... }`. |

Errors travel as `{ code, message }` and are normalized to `IpcError` in
`src/lib/ipc.ts`; the UI surfaces them as explicit `role="alert"` messages.
Window close and app exit stop and join the background worker via
`AppState::shutdown()`.

## Structure

```text
src/                       Svelte + TypeScript frontend
  lib/components/          Tab navigation and empty state primitives
  lib/screens/             Activity / Tasks / Profile empty screens
  lib/i18n.ts              EN/RU UI resources (default EN)
  lib/ipc.ts               Typed IPC wrappers and error normalization
src-tauri/                 Rust backend and Tauri 2 configuration
scripts/smoke-launch.sh    Local/CI launch smoke check
.github/workflows/         Tauri skeleton CI checks
```

## Scope boundaries

- No GitHub API calls, authentication, Device Flow, storage or notifications.
- No settings window, theme toggle, notification centre or custom window
  lifecycle work from tasks #10/#11/#13/#21/#22.
- The localization dictionary is ready for EN/RU, but the language switch is
  part of task #24.

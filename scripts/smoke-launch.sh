#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

SMOKE_EXIT_MS="${GITHUB_WIDGET_SMOKE_EXIT_MS:-3000}"
TARGET_DIR="${CARGO_TARGET_DIR:-src-tauri/target}"

if [[ "${SMOKE_SKIP_BUILD:-0}" != "1" ]]; then
  echo "Building the debug desktop shell..."
  npm run tauri build -- --debug --no-bundle
fi

BIN="$TARGET_DIR/debug/github-desktop-widget"
if [[ "${OS:-$(uname -s)}" == "Windows_NT" ]]; then
  BIN="$BIN.exe"
fi

if [[ ! -x "$BIN" ]]; then
  echo "Desktop binary not found: $BIN" >&2
  exit 1
fi

LOG_FILE="$(mktemp "${TMPDIR:-/tmp}/github-desktop-widget-smoke.XXXXXX.log")"
trap 'rm -f "$LOG_FILE"' EXIT

echo "Launching $BIN (auto-exit after ${SMOKE_EXIT_MS} ms)..."
START_SECONDS="$(date +%s)"
set +e
GITHUB_WIDGET_SMOKE_EXIT_MS="$SMOKE_EXIT_MS" "$BIN" >"$LOG_FILE" 2>&1
STATUS=$?
set -e
ELAPSED=$(( $(date +%s) - START_SECONDS ))

if [[ -s "$LOG_FILE" ]]; then
  echo "--- application output ---"
  cat "$LOG_FILE"
  echo "--------------------------"
fi

if [[ "$STATUS" -ne 0 ]]; then
  echo "Smoke launch failed with exit code $STATUS" >&2
  exit "$STATUS"
fi

if ! grep -q "smoke: main window created: true" "$LOG_FILE"; then
  echo "Smoke launch did not report a created main window" >&2
  exit 1
fi

echo "Smoke launch passed: process started, stayed up for ${ELAPSED}s and exited gracefully."

#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

package_dirs=()
if [[ -f package.json ]]; then
  package_dirs+=(".")
else
  while IFS= read -r package_file; do
    [[ -n "$package_file" ]] && package_dirs+=("$(dirname "$package_file")")
  done < <(
    find . -type f -name package.json \
      -not -path './.git/*' \
      -not -path '*/node_modules/*' \
      | sort
  )
fi

if [[ ${#package_dirs[@]} -eq 0 ]]; then
  echo "No package.json found; frontend checks skipped."
  exit 0
fi

if ! command -v node >/dev/null 2>&1; then
  echo "Node.js is required when package.json is present." >&2
  exit 1
fi

has_script() {
  node -e '
    const pkg = require("./package.json");
    process.exit(pkg.scripts && pkg.scripts[process.argv[1]] ? 0 : 1);
  ' "$1"
}

run_frontend_scripts() {
  if has_script lint; then
    "$@" run lint
  else
    echo '  note: no "lint" script in package.json; lint skipped.'
  fi

  if has_script typecheck; then
    "$@" run typecheck
  elif has_script check; then
    "$@" run check
  else
    echo '  note: no "typecheck" or "check" script in package.json; typecheck skipped.'
  fi

  if has_script test; then
    "$@" run test
  else
    echo '  note: no "test" script in package.json; tests skipped.'
  fi
}

for package_dir in "${package_dirs[@]}"; do
  echo "==> Frontend checks in $package_dir"
  (
    cd "$package_dir"

    if [[ -f pnpm-lock.yaml ]]; then
      corepack pnpm install --frozen-lockfile
      run_frontend_scripts corepack pnpm
    elif [[ -f yarn.lock ]]; then
      if corepack yarn --version | grep -q '^1\.'; then
        corepack yarn install --frozen-lockfile
      else
        corepack yarn install --immutable
      fi
      run_frontend_scripts corepack yarn
    elif [[ -f package-lock.json ]]; then
      npm ci
      run_frontend_scripts npm
    else
      echo "package.json found without a supported lockfile (package-lock.json, pnpm-lock.yaml, or yarn.lock)." >&2
      exit 1
    fi
  )
done

echo "Frontend checks passed."

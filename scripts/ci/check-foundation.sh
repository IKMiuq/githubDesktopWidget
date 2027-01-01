#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

echo "==> Repository baseline checks"

if [[ ! -s README.md ]]; then
  echo "README.md is missing or empty." >&2
  exit 1
fi

if git rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "==> Checking whitespace and conflict markers in changes"
  git diff --check
  git diff --cached --check

  base_ref="${CI_BASE_REF:-}"
  if [[ -n "$base_ref" ]] && git rev-parse --verify --quiet "${base_ref}^{commit}" >/dev/null; then
    git diff --check "${base_ref}...HEAD"
  elif git rev-parse --verify --quiet origin/dev >/dev/null; then
    git diff --check origin/dev...HEAD
  fi

  echo "==> Scanning tracked files for conflict markers"
  if git grep -lI -E '^(<<<<<<< |=======$|>>>>>>> )' -- .; then
    echo "Unresolved merge conflict marker found." >&2
    exit 1
  fi

  echo "==> Scanning tracked files for common secret patterns"
  secret_pattern='(gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,}|-----BEGIN [A-Z ]*PRIVATE KEY-----)'
  if git grep -lI -E "$secret_pattern" -- . ':!scripts/ci/check-foundation.sh'; then
    echo "Potential secret detected in tracked file(s) listed above." >&2
    exit 1
  fi
fi

echo "==> Validating GitHub Actions workflow YAML"
if command -v ruby >/dev/null 2>&1; then
  ruby -rpsych -e '
    files = Dir.glob(".github/workflows/*.{yml,yaml}").sort
    abort "No workflow files found." if files.empty?
    files.each do |file|
      begin
        Psych.parse_file(file)
      rescue Psych::SyntaxError => e
        warn "Invalid YAML in #{file}: #{e.message}"
        exit 1
      end
    end
    puts "Validated #{files.length} workflow file(s)."
  '
else
  echo "Ruby is required to validate workflow YAML." >&2
  exit 1
fi

echo "==> Checking shell script syntax"
while IFS= read -r script_file; do
  bash -n "$script_file"
  echo "  ok $script_file"
done < <(
  find . -type f -name '*.sh' \
    -not -path './.git/*' \
    -not -path './node_modules/*' \
    -not -path './target/*' \
    -not -path './vendor/*' \
    | sort
)

echo "Foundation checks passed."

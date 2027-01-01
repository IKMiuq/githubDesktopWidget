#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

manifests=()
if [[ -f Cargo.toml ]]; then
  manifests+=("Cargo.toml")
else
  while IFS= read -r manifest; do
    [[ -n "$manifest" ]] && manifests+=("$manifest")
  done < <(
    find . -type f -name Cargo.toml \
      -not -path './.git/*' \
      -not -path './node_modules/*' \
      -not -path '*/target/*' \
      -not -path './vendor/*' \
      | sort
  )
fi

if [[ ${#manifests[@]} -eq 0 ]]; then
  echo "No Cargo.toml found; Rust checks skipped."
  exit 0
fi

for manifest in "${manifests[@]}"; do
  echo "==> Rust checks for $manifest"
  cargo fmt --manifest-path "$manifest" --all -- --check
  cargo clippy --manifest-path "$manifest" --workspace --all-targets --all-features -- -D warnings
  cargo test --manifest-path "$manifest" --workspace --all-targets
done

echo "Rust checks passed."

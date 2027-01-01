#!/usr/bin/env bash
set -euo pipefail

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$repo_root"

./scripts/ci/check-foundation.sh
./scripts/ci/check-rust.sh
./scripts/ci/check-frontend.sh

echo "All available local CI checks passed."

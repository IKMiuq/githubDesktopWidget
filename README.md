# githubDesktopWidget
A crossplatform widget for monitoring github activity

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

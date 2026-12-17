---
title: CI, Taskfile and hooks
applyTo: ".github/workflows/**,Taskfile.dist.yaml,**/Taskfile.dist.yaml,.pre-commit-config.yaml"
summary: Keep task ci, ci.yml and the hooks in sync. Pin each action and use least privilege.
---

# CI, Taskfile and hooks stay in sync

- The `ci` task in `Taskfile.dist.yaml` mirrors the jobs in `.github/workflows/ci.yml`. If
  a change adds, removes or renames a CI job, or changes its flags, make the same change to
  `task ci` and to the task that it calls. Apply this rule in the other direction too. Flag
  each difference in review.
- Local hooks in `.pre-commit-config.yaml` call Taskfile tasks. The hooks must not contain
  copies of the commands.
- Pin each `uses:` to a full 40-character commit SHA, with a `# vX.Y.Z` comment. Reject tag
  refs and branch refs.
- The workflow sets `permissions: {}` at the top. Each job sets the least privilege that it
  needs. Each `actions/checkout` sets `persist-credentials: false`.
- Do not use `pull_request_target`. Do not put `${{ github.event.* }}` or other untrusted
  expressions directly in `run:`. Pass them through `env:`.
- Do not rename `publish-crates-io.yml` or its `crates-io` environment. The crates.io
  trusted publishing configuration names both. Deploy jobs run in their own tag-restricted
  environment. Each deploy job `needs:` a verification job.
- `scripts/check-branch.sh` is the single definition of the allowed branch names. The
  Taskfile, the hook and the CI `branch` job use it.
- If a new job must pass before a merge, also add it to branch protection. Say this in the
  PR.
- The TCK and conformance suites use their own test harness (`harness = false`), which
  nextest cannot list. `NEXTEST_FILTER` in the Taskfile and the `-E` filter in the CI
  `test` and `coverage` jobs exclude them, and a `cargo test --test tck --test conformance`
  step runs them. Keep the filter and that step the same in both places.
- CI-only jobs, with no task: `coverage` upload, `semver`, and every job in `security.yml`
  (CodeQL, clippy and zizmor SARIF, SBOM). They report; they do not gate.


---
title: Crate and releases
applyTo: "Cargo.toml,release-plz.toml,.github/workflows/release-plz.yml,.github/workflows/publish-crates-io.yml,CHANGELOG.md"
summary: Crate metadata, deny policy, release-plz release PRs and trusted publishing.
---

# Crate and releases

- Versions use SemVer 2.0, as Cargo interprets it. Pre-releases (`-rc.1`) are permitted.
  Build metadata (`+...`) is not permitted.
- release-plz release PRs manage the version and `CHANGELOG.md`. In feature PRs, do not
  bump the version or edit generated changelog entries by hand.
- The crate has `description`, `license`, `repository`, `readme`, `keywords` (5 or fewer),
  `categories` (valid crates.io slugs) and `rust-version`.
- `rust-version` follows the lowest version that `decypher` and the code need. You can
  raise it. A raise needs a minor release and a changelog note. Never raise it in a patch
  release.
- New dependencies must pass `cargo deny check`: allowed licenses, no advisories, no git
  or unknown-registry sources.
- The `exclude` list in `Cargo.toml` keeps the TCK, the conformance suite, the fuzz crate
  and Docker files out of the package. `cargo package --list` must still show `LICENSES/`,
  `README.md`, `docs/mermaid.html` and `benches/`.
- release-plz runs in git-only mode. It creates the tags and the GitHub Releases.
  `publish-crates-io.yml` publishes from the tag in the `crates-io` environment with
  trusted publishing (`id-token: write`, no `CARGO_REGISTRY_TOKEN` secret: the token
  comes from `crates-io-auth-action` for each run). Keep this setup.
- The imperative verb in each commit subject sets the changelog group and the bump
  (`release-plz.toml`). In 0.x, an addition is a patch bump and a breaking change is a minor
  bump. A `custom_major_increment_regex` on a 0.x crate is a bug. If a subject hides a
  feature behind "Update ...", the changelog puts it under Changed. Flag it.

# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.3.5](https://github.com/sunsided/petgraph-decypher/compare/v0.3.4...v0.3.5) - 2026-12-19

### Changed

- Say that the publish token comes from the auth action
- Write the publish log outside the package

## [0.3.4](https://github.com/sunsided/petgraph-decypher/compare/v0.3.3...v0.3.4) - 2026-12-19

### Added

- Add contributing guide
- Add git hooks and review rules for humans and Copilot
- Add a query fuzz target, property tests and benchmarks
- Add a function conformance suite recorded from Neo4j

### Changed

- Describe the reset of a full regex cache
- Set the exports of an empty OPTIONAL CALL to null
- Run EXISTS, COUNT, COLLECT and CALL subqueries
- Keep the regex cache fresh and compute each norm once
- Evaluate the Cypher 25 expressions and functions
- Format floats as Java's Double.toString does
- Create dynamic labels and types in CREATE and MERGE
- Quote map keys and name the wrong atan2 argument
- Build fuzz targets for the runner's host in CI
- Split long functions into documented helpers
- Make numeric conversions explicit
- Document every item, private ones included
- Apply mechanical pedantic clippy fixes
- Split the query tests into themed modules
- Enable pedantic and documentation lints, and drop mod.rs files
- Declare the MSRV and add README badges
- Render mermaid diagrams on docs.rs and doctest the README
- Declare licenses per file with REUSE
- Check dependencies and spelling, and cool down Dependabot
- Report test coverage to Codecov
- Mirror CI checks in the Taskfile and harden the workflows
- Reject a negative round() precision
- Match Neo4j 5.26 in function edge cases
- Upgrade decypher to 0.6.1

### Fixed

- Fix query engine bugs found in the audit

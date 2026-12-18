---
title: TCK and conformance suites
applyTo: "tests/tck/**,tests/tck.rs,tests/conformance/**,tests/conformance.rs,tests/conformance_record.rs"
summary: Vendored TCK stays verbatim; known-failure lists change only with the code they describe.
---

# TCK and conformance suites

- `tests/tck/features/` and `tests/tck/graphs/` are the openCypher TCK, copied unmodified
  (`tests/tck/UPSTREAM.toml`). Do not edit them. An update replaces them as a whole and
  changes `UPSTREAM.toml` in the same commit.
- `tests/conformance/features/` holds results recorded from Neo4j 5.26, and from Neo4j
  2026.10 for the `cypher25` family (`task conformance:record`). Do not edit recorded results by hand.
- `known_failures.txt` changes only together with the code that makes a scenario pass or
  fail. A newly failing scenario is a regression: fix it, do not bless it. Each added entry
  needs a reason in the PR.
- The README numbers (passing scenarios, known failures) match the suites. Update them in
  the same PR.

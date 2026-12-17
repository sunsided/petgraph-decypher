---
title: Query engine
applyTo: "src/exec/**,src/exec.rs,src/prepared.rs,src/value.rs,src/graph.rs,src/element.rs"
summary: Rollback, deferred deletes, iterative search, shared rows, Neo4j semantics and conformance coverage.
---

# Query engine

- A failed query leaves the graph unchanged. Every change goes through `Access`
  (`src/exec/mutate.rs`), which logs how to undo it. Flag a write to the graph that
  bypasses `Access`.
- `DELETE` only marks elements. `apply_deletes` removes them when the query has succeeded,
  in descending index order for `petgraph::Graph`. Indices stay valid while the query runs.
- Recursion depth must not grow with the graph. The variable-length search uses an
  explicit stack. Recursion that follows the pattern or expression size is fine.
- Rows share their values (`Rc<Value>`). Do not copy a list or map per row.
- Semantics follow Neo4j 5. A behavior change needs a test in `tests/query_tests.rs`, and,
  for functions, a scenario in `tests/conformance/features/`. Cite the TCK scenario or the
  Neo4j behavior that it matches.
- A feature that the engine does not support fails with `CypherError::Unsupported`. It
  never runs with different semantics.
- A new function has an entry in `SCALARS` or `AGGREGATES` (`src/exec/functions.rs`), a
  signature in the catalog of `Query::new` if decypher does not know it, and conformance
  scenarios.
- `Value::order` is a total order, and `equivalent` agrees with it
  (`tests/properties.rs`). `cypher_eq` follows Cypher's three-valued logic.

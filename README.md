# petgraph-decypher

[![crates.io](https://img.shields.io/crates/v/petgraph-decypher.svg)](https://crates.io/crates/petgraph-decypher)
[![docs.rs](https://img.shields.io/docsrs/petgraph-decypher)](https://docs.rs/petgraph-decypher)
[![CI](https://github.com/sunsided/petgraph-decypher/actions/workflows/ci.yml/badge.svg)](https://github.com/sunsided/petgraph-decypher/actions/workflows/ci.yml)
[![codecov](https://codecov.io/gh/sunsided/petgraph-decypher/graph/badge.svg)](https://codecov.io/gh/sunsided/petgraph-decypher)
[![MSRV](https://img.shields.io/crates/msrv/petgraph-decypher)](https://crates.io/crates/petgraph-decypher)
[![License](https://img.shields.io/crates/l/petgraph-decypher)](https://github.com/sunsided/petgraph-decypher#license)
[![unsafe forbidden](https://img.shields.io/badge/unsafe-forbidden-success.svg)](https://github.com/rust-secure-code/safety-dance/)

<!-- START doctoc generated TOC please keep comment here to allow auto update -->
<!-- DON'T EDIT THIS SECTION, INSTEAD RE-RUN doctoc TO UPDATE -->

- [Overview](#overview)
- [What works](#what-works)
- [openCypher conformance](#opencypher-conformance)
- [API](#api)
  - [Selections and petgraph algorithms](#selections-and-petgraph-algorithms)
  - [Custom node and edge types](#custom-node-and-edge-types)
  - [Node and edge data](#node-and-edge-data)
- [MSRV](#msrv)
- [Contributing](#contributing)
- [License](#license)

<!-- END doctoc -->

Cypher-compatible front-end for [`petgraph`](https://crates.io/crates/petgraph):
build, query, and mutate graphs with
[openCypher](https://opencypher.org/)-compatible queries.

<div align="center">
  <img src="https://raw.githubusercontent.com/sunsided/petgraph-decypher/refs/heads/main/.readme/banner.png" alt="petgraph-decypher crate hero picture" />
</div>

This project is independent and is not affiliated with, endorsed by, or sponsored by Neo4j, Inc.
Cypher® and Neo4j® are registered trademarks of Neo4j, Inc.

## Overview

`petgraph-decypher` runs openCypher queries against `petgraph` graphs:

1. Build graphs with `CREATE` / `MERGE`.
2. Query and mutate any `Graph<N, E>` or `StableGraph<N, E>`, using the bundled
   `NodeData` / `EdgeData` weights or your own.
3. Select a slice of a graph with Cypher and run petgraph algorithms on it.
4. Write a graph back out as a Cypher script.

Queries are parsed and analyzed by [`decypher`](https://crates.io/crates/decypher)
and executed directly on its high-level IR; results reference nodes and
relationships by their petgraph index.

```rust
use petgraph_decypher::{PetgraphCypher, PetgraphCypherMut, Value, build_graph_from_cypher};

let mut graph = build_graph_from_cypher(
    "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
).unwrap();
graph.cypher_mut("MATCH (p:Person {name: 'Bob'}) SET p.age = 42").unwrap();

let result = graph.cypher("MATCH (a)-[:KNOWS]->(b) RETURN a.name, b.age").unwrap();
assert_eq!(result.columns(), ["a.name", "b.age"]);
let row = result.rows().next().unwrap();
assert_eq!(row.get("b.age"), Some(&Value::from(42)));
```

## What works

| Feature | Status |
|---------|--------|
| `MATCH`, `OPTIONAL MATCH`, `WHERE`, `WITH`, `UNWIND`, `RETURN`, `UNION [ALL]`, `;`-separated statements | ✅ |
| `DISTINCT`, `ORDER BY`, `SKIP`, `LIMIT`, aggregation (`count`, `sum`, `avg`, `min`, `max`, `collect`, `stDev`, percentiles) | ✅ |
| `CREATE`, `MERGE` (`ON CREATE` / `ON MATCH`) with static and dynamic labels and types (`:A&$(expr)`), `SET`, `REMOVE`, `[DETACH] DELETE`, `FOREACH` | ✅ |
| Variable-length relationships (`*1..3`), path variables, `WHERE` inside node or relationship patterns, label expressions (`:A\|B`, `:!A`) and dynamic labels (`:$(expr)`, `:$any(expr)`) when matching | ✅ |
| Parameters (`$name`), dynamic properties (`n[key]`, `SET n[key] = …`, `REMOVE n[key]`), dynamic labels in `SET` / `REMOVE`, list/pattern comprehensions, quantifiers, `reduce`, `CASE`, map projection, list slices | ✅ |
| Scalar, string, math, list and graph functions (`labels`, `type`, `nodes`, `keys`, `toUpper`, `substring`, `sqrt`, `range`, …) | ✅ |
| Newer functions: `to…OrNull`, `to…List`, `isEmpty`, `isNaN`, `nullIf`, `char_length`, `lower` / `upper` / `btrim`, `valueType`, `elementId`, `randomUUID`, `timestamp`, `round(x, precision, mode)`, `var` / `varP`, `normalize`, `cosh` / `sinh` / `tanh` / `coth`, `vector.similarity.cosine` / `.euclidean` | ✅ |
| Cypher 25 expressions: `=~`, `\|\|` concatenation, type predicates (`IS ::`), `IS NORMALIZED`, `allReduce`, map comprehensions, interpolated strings (`s'…{x}…'`) | ✅ |
| `EXISTS { … }` / `COUNT { … }` / `COLLECT { … }` subqueries, `[OPTIONAL] CALL { … }` with `(x)`, `(*)` and `()` scopes, also with `UNION` in the body | ✅ |
| `shortestPath` / `allShortestPaths` / `SHORTEST` / `ANY`, quantified path patterns (`((a)-->(b)){1,3}`), `WALK` / `ACYCLIC`, `REPEATABLE ELEMENTS` | ❌ |
| Temporal types and functions (`date()`, `duration()`, …), `IS BEFORE` / `IS AFTER` | ❌ |
| `CALL { … } IN TRANSACTIONS`, procedures, `LOAD CSV` | ❌ |
| Cypher 25 query composition (`NEXT`, `WHEN`, `{ … }`), `SHOW`, `EXPLAIN` / `PROFILE` | ❌ |
| Spatial functions (`point`, `distance`) | ❌ |

Queries using a feature marked ❌ fail with an error (a parse error or
`CypherError::Unsupported`) instead of running with different semantics.

## openCypher conformance

`cargo test --test tck` executes the official openCypher TCK (release 2024.3,
vendored in [`tests/tck`](https://github.com/sunsided/petgraph-decypher/blob/main/tests/tck/README.md)) against petgraph graphs and
compares result tables, errors and side effects: **2773 of 3897 scenarios
pass**. Of the 1073 failing, most need temporal types; the others are
argument errors that decypher reports while preparing a query where the
TCK expects them at runtime, and four
queries the TCK rejects but Neo4j, and so decypher, accepts. They are
listed in `tests/tck/known_failures.txt`; the test fails if a new scenario
breaks or a listed one starts passing.

`cargo test --test conformance` checks every built-in function on a petgraph
graph against results recorded from Neo4j 5.26, and the Cypher 25 functions
and operators against Neo4j 2026.10: 1974 scenarios over typical, edge-case
and wrongly typed arguments, of which 1876 match. The 98 others are
deliberate differences, listed in
[`tests/conformance`](https://github.com/sunsided/petgraph-decypher/blob/main/tests/conformance/README.md). `tests/it/path_oracle.rs`
checks variable-length matches and the path functions against a reference
breadth-first search on random graphs.

## API

```rust
use petgraph::stable_graph::StableGraph;
use petgraph_decypher::{EdgeData, NodeData, Parameters, PetgraphCypher, Query, Value};

// Run a query once …
let mut graph = StableGraph::<NodeData, EdgeData>::new();
use petgraph_decypher::PetgraphCypherMut;
graph.cypher_mut("UNWIND range(1, 3) AS i CREATE (:Item {id: i})").unwrap();

// … or prepare it once and execute it many times.
let by_id = Query::new("MATCH (n:Item {id: $id}) RETURN n").unwrap();
let params = Parameters::from([("id".to_string(), Value::from(2))]);
let result = by_id.execute(&graph, &params).unwrap();
let Some(Value::Node(n)) = result.column("n").next() else { unreachable!() };
assert_eq!(graph[*n].properties["id"], Value::from(2));
```

- `PetgraphCypher::cypher` / `cypher_params` run read-only queries on any
  `CypherGraph` (`Graph` and `StableGraph`).
- `PetgraphCypherMut::cypher_mut` / `cypher_mut_params` run any query and
  return its rows.
- `Query::new` parses and analyzes once; `execute` / `execute_mut` run it.
- `QueryResult` has `columns()`, `rows()` (with `Row::get(column)`),
  `column(name)` and `into_rows()`. Column names follow Cypher:
  `RETURN n.name` produces column `n.name`.
- `Value` covers `null`, booleans, integers, floats, strings, lists, maps,
  `Node(NodeIndex)`, `Relationship(EdgeIndex)` and `Path`.
- `PetgraphCypher::cypher_select` (or `Selection::from_result`) collects the
  nodes, relationships and paths a query returns into a `Selection`.
- `to_cypher_create(&graph)` writes any graph as a script of `CREATE`
  clauses that `build_graph_from_cypher` reads back.

`DELETE` is applied when the query finishes. On a `Graph`, removing an
element moves the last element into its slot, so indices of *other* elements
may change, including node and relationship values in the result of the
deleting query itself; use a `StableGraph` when indices must stay valid.
`id()` and `elementId()` are derived from the index, so they change with it.
A query that fails leaves the graph unchanged.

### Selections and petgraph algorithms

Select a slice of the graph with Cypher, then analyze it with petgraph.
`Selection::induced` and `Selection::edge_filtered` are views that keep the
original indices, so algorithm results refer to the original graph;
`Selection::subgraph` copies the slice into a new graph with a mapping back.

```rust
use petgraph::algo::tarjan_scc;
use petgraph_decypher::{PetgraphCypher, build_graph_from_cypher};

let graph = build_graph_from_cypher(
    "CREATE (a:Page)-[:LINKS]->(b:Page)-[:LINKS]->(a), (b)-[:LINKS]->(:Ad)",
).unwrap();
let pages = graph.cypher_select("MATCH (p:Page) RETURN p").unwrap();
let components = tarjan_scc(&pages.induced(&graph)); // NodeIndex of `graph`
assert_eq!(components[0].len(), 2);
```

### Custom node and edge types

Implement `CypherNode` / `CypherEdge` (labels, type and property access) to
query your own weights, and `CypherNodeMut` / `CypherEdgeMut` (construction
and updates) to mutate them. See `CustomNode` / `CustomEdge` in
`tests/it/query.rs`.

### Node and edge data

```rust
# use petgraph_decypher::Properties;
pub struct NodeData {
    pub variable:   Option<String>, // the CREATE pattern variable, if any
    pub labels:     Vec<String>,
    pub properties: Properties,     // BTreeMap<String, Value>
}

pub struct EdgeData {
    pub variable:   Option<String>,
    pub rel_type:   String,
    pub properties: Properties,
}
```

`examples/indiana_jones.rs` builds a small movie graph and runs read,
aggregation and mutation queries against it.

## MSRV

The minimum supported Rust version is 1.94, set by `decypher`. Raising it is not a
breaking change.

## Contributing

See [CONTRIBUTING.md](https://github.com/sunsided/petgraph-decypher/blob/main/CONTRIBUTING.md).

## License

Licensed under either of [EUPL-1.2](https://github.com/sunsided/petgraph-decypher/blob/main/LICENSE-EUPL), [MIT](https://github.com/sunsided/petgraph-decypher/blob/main/LICENSE-MIT) or
[Apache-2.0](https://github.com/sunsided/petgraph-decypher/blob/main/LICENSE-APACHE) at your option.

The code in `examples/` is public domain ([CC0-1.0](https://github.com/sunsided/petgraph-decypher/blob/main/LICENSES/CC0-1.0.txt)): copy it into
anything. The vendored openCypher TCK in `tests/tck/` keeps its Apache-2.0 license.

Unless you explicitly state otherwise, any contribution intentionally submitted for
inclusion in this work by you shall be licensed as above, without any additional terms or
conditions.

# Function conformance suite

Checks every built-in function of the engine on a petgraph graph against
what Neo4j 5.26 returns for the same query.

- `cases.rs` and `cases/*.rs` list the cases: per function, the candidate
  values of each argument (typical values, edge cases such as `NaN`, empty
  strings and negative indices, `null`, and wrongly typed values).
  [`constraint-search`](https://crates.io/crates/constraint-search) expands
  them into every combination with at most one `null`. Functions whose
  values differ between servers (`id`, `elementId`, `rand`, `randomUUID`,
  `timestamp`) are checked by their type and properties instead.
- `graphs/functions/functions.cypher` is the graph every case runs on.
- `features/*.feature` hold the cases with Neo4j's results as expectations,
  in the openCypher TCK format. They are generated; do not edit them.
- `known_failures.txt` lists where the engine knowingly differs from Neo4j.
  Its ids are `<file>:<scenario name>`, and a scenario's name is its
  function and query, so adding cases does not shift them.

`cargo test --test conformance` (or `task test:conformance`) runs the
features with the TCK runner, offline. It first checks that every function
in `src/exec/functions.rs` has a scenario that checks a result table and
is not a known failure. Floats compare to 14 significant
digits, since the JVM's and Rust's math libraries may differ in the last
bits. `CONFORMANCE_FILTER`, `CONFORMANCE_VERBOSE` and `CONFORMANCE_BLESS`
work as their `TCK_*` counterparts.

## Re-recording

After adding cases, record them from Neo4j (needs Docker):

```sh
task conformance:record
```

This starts Neo4j 5.26 from `docker-compose.yml`, runs
`tests/conformance_record.rs` with `NEO4J5_URL` set, and rewrites
`features/`. Then run the suite and either fix the engine or, for an
intended difference, regenerate the known failures:

```sh
CONFORMANCE_BLESS=1 cargo test --test conformance
```

## Known differences

- `var`, `varP`, `exists(n.prop)` and `length()` of a string or a list:
  kept by the engine, gone from Neo4j 5. `var`, `varP` and `exists` are
  checked by hand in `tests/function_tests.rs` instead.
- `range()` with a `null` argument is `null` (null propagation); Neo4j 5.26
  raises a `TypeError`.
- `range(0, -1, 2)`: the openCypher TCK wants `[]` when the step points away
  from the end; Neo4j returns `[0]`.
- `round(x, precision)` with a negative precision rounds to tens, hundreds,
  …, an extension of this engine; Neo4j 5.26 rejects it.
- Errors that Neo4j reports while planning (a literal of the wrong type, a
  percentile outside `0.0..1.0`) are raised when the engine runs the query,
  or the other way round. A percentile outside `0.0..1.0` or `null` over
  no input rows is not rejected at all: the engine never sees it.

# Function conformance suite

Checks every built-in function of the engine on a petgraph graph against
what Neo4j 5.26 returns for the same query. The `cypher25` family checks the
functions and operators that Neo4j 5.26 lacks against Neo4j 2026.10, with
the query prefixed by `CYPHER 25`.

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

This starts Neo4j 5.26 and 2026.10 from `docker-compose.yml`, runs
`tests/conformance_record.rs` with `NEO4J5_URL` and `NEO4J25_URL` set, and
rewrites `features/`. Without `NEO4J25_URL`, the recorder keeps the
`cypher25` family as it is. Then run the suite and either fix the engine or, for an
intended difference, regenerate the known failures:

```sh
CONFORMANCE_BLESS=1 cargo test --test conformance
```

## Known differences

- `var`, `varP`, `exists(n.prop)` and `length()` of a string or a list:
  kept by the engine, gone from Neo4j 5. `var`, `varP` and `exists` are
  checked by hand in `tests/it/functions.rs` instead.
- `range()` with a `null` argument is `null`, by Cypher's null propagation,
  as in Memgraph; the TCK says nothing, and Neo4j raises a `TypeError`
  (undocumented, through 2026.11).
- `range(0, -1, 2)` is `[]`, as the openCypher TCK (List11), the Neo4j
  manual, Memgraph, FalkorDB and Apache AGE have it; Neo4j 5.26 returns
  `[0]`, a bug fixed in Neo4j 2026.11.
- `=~` uses the [`regex`](https://docs.rs/regex) crate, not Java's
  regular expressions. Most patterns behave the same. Backreferences and
  lookaround are errors, and `\w`, `\d` and `\s` match Unicode characters
  (`'é' =~ '\w'` is `true`; Neo4j gives `false`).
- Errors that Neo4j reports while planning (a literal of the wrong type, a
  percentile outside `0.0..1.0`) are raised when the engine runs the query,
  or the other way round. A percentile outside `0.0..1.0` or `null` over
  no input rows is not rejected at all: the engine never sees it. Neo4j
  also checks the operand types of `||` and `=~` while planning. At
  runtime it gives `null` for `1 =~ 'a'`, and so does the engine.

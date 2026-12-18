//! `EXISTS`, `COUNT`, `COLLECT` and `CALL` subqueries, with the results
//! Neo4j 2026.10 gives for the same queries.

use petgraph::Graph;
use petgraph_decypher::{
    CypherError, EdgeData, NodeData, PetgraphCypher, PetgraphCypherMut, QueryResult, Value,
};

/// The graph `(1)-[:R]->(2)`, `(1)-[:R]->(3)` and `(4)`, of `:P` nodes with
/// the property `n`.
fn graph() -> Graph<NodeData, EdgeData> {
    let mut g = Graph::new();
    g.cypher_mut("CREATE (a:P {n: 1})-[:R]->(:P {n: 2}), (a)-[:R]->(:P {n: 3}), (:P {n: 4})")
        .unwrap();
    g
}

/// The rows of `result`, each as its values in column order.
fn rows(result: &QueryResult) -> Vec<Vec<Value>> {
    result.rows().map(|row| row.values().to_vec()).collect()
}

/// The rows of `query` on [`graph`].
///
/// # Panics
///
/// Panics if the query fails.
fn run(query: &str) -> Vec<Vec<Value>> {
    rows(
        &graph()
            .cypher(query)
            .unwrap_or_else(|e| panic!("{query}: {e}")),
    )
}

/// A row of integers and `null`s (`None`).
fn ints<const N: usize>(values: [Option<i64>; N]) -> Vec<Value> {
    values
        .into_iter()
        .map(|v| v.map_or(Value::Null, Value::from))
        .collect()
}

/// `EXISTS`, `COUNT` and `COLLECT` read the outer variables.
#[test]
fn expression_subqueries() {
    let result = run(
        "MATCH (p:P) RETURN p.n AS n, EXISTS { (p)-->() } AS e, COUNT { (p)-->() } AS c, \
         COLLECT { MATCH (p)-->(q) RETURN q.n ORDER BY q.n } AS l ORDER BY n",
    );
    let row = |n: i64, e: bool, c: i64, l: Vec<i64>| {
        vec![
            Value::from(n),
            Value::from(e),
            Value::from(c),
            Value::from(l),
        ]
    };
    assert_eq!(
        result,
        [
            row(1, true, 2, vec![2, 3]),
            row(2, false, 0, vec![]),
            row(3, false, 0, vec![]),
            row(4, false, 0, vec![]),
        ]
    );
    assert_eq!(
        run("MATCH (p:P) WHERE EXISTS { MATCH (p)-->(q) WHERE q.n > 2 } RETURN p.n AS n"),
        [ints([Some(1)])]
    );
}

/// A body without `RETURN` counts its rows, and `UNION` removes duplicates.
#[test]
fn subquery_bodies() {
    assert_eq!(
        run(
            "RETURN EXISTS { RETURN 1 } AS a, EXISTS { UNWIND [] AS x RETURN x } AS b, \
             COUNT { UNWIND [1, 2, 3] AS x } AS c"
        ),
        [vec![Value::from(true), Value::from(false), Value::from(3)]]
    );
    assert_eq!(
        run("MATCH (p:P) RETURN COUNT { MATCH (p)-->(q) RETURN q.n \
             UNION MATCH (p)-->(q) RETURN q.n } AS c ORDER BY c"),
        [
            ints([Some(0)]),
            ints([Some(0)]),
            ints([Some(0)]),
            ints([Some(2)])
        ]
    );
}

/// A subquery expression cannot change the graph, and `COLLECT` needs one
/// column.
#[test]
fn subquery_expression_errors() {
    let mut g = graph();
    assert!(
        g.cypher_mut("MATCH (p:P) WHERE EXISTS { MATCH (p) SET p.x = 1 } RETURN p")
            .is_err()
    );
    assert!(matches!(
        g.cypher("MATCH (p:P) RETURN COLLECT { MATCH (p)-->(q) RETURN q.n AS a, q.n AS b } AS c"),
        Err(CypherError::InvalidQuery(_))
    ));
}

/// `CALL` joins each row with the rows of its body; `OPTIONAL CALL` keeps
/// rows without a match.
#[test]
fn call_subqueries() {
    assert_eq!(
        run(
            "MATCH (p:P) CALL (p) { MATCH (p)-->(q) RETURN q.n AS m } RETURN p.n AS n, m ORDER BY n, m"
        ),
        [ints([Some(1), Some(2)]), ints([Some(1), Some(3)])]
    );
    assert_eq!(
        run(
            "MATCH (p:P) OPTIONAL CALL (p) { MATCH (p)-->(q) RETURN q.n AS m } \
             RETURN p.n AS n, m ORDER BY n, m"
        ),
        [
            ints([Some(1), Some(2)]),
            ints([Some(1), Some(3)]),
            ints([Some(2), None]),
            ints([Some(3), None]),
            ints([Some(4), None]),
        ]
    );
    assert_eq!(
        run(
            "MATCH (p:P) CALL (p) { MATCH (p)-->(q) RETURN count(q) AS k } RETURN p.n AS n, k ORDER BY n"
        ),
        [
            ints([Some(1), Some(2)]),
            ints([Some(2), Some(0)]),
            ints([Some(3), Some(0)]),
            ints([Some(4), Some(0)]),
        ]
    );
    assert_eq!(
        run(
            "UNWIND [1, 2] AS x CALL (x) { RETURN x * 10 AS y UNION RETURN x * 100 AS y } RETURN x, y ORDER BY x, y"
        ),
        [
            ints([Some(1), Some(10)]),
            ints([Some(1), Some(100)]),
            ints([Some(2), Some(20)]),
            ints([Some(2), Some(200)]),
        ]
    );
}

/// A `CALL` body without `RETURN` changes the graph and keeps each row.
#[test]
fn call_subquery_writes() {
    let mut g = graph();
    let result = g
        .cypher_mut("MATCH (p:P) CALL (p) { SET p.seen = true } RETURN count(*) AS c")
        .unwrap();
    assert_eq!(rows(&result), [ints([Some(4)])]);
    let seen = g
        .cypher("MATCH (p:P) WHERE p.seen RETURN count(*) AS c")
        .unwrap();
    assert_eq!(rows(&seen), [ints([Some(4)])]);
    assert!(
        g.cypher("MATCH (p:P) CALL (p) { SET p.x = 1 } RETURN p")
            .is_err()
    );
}

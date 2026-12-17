//! Benchmarks for query execution on a generated social graph: lookups,
//! expansions, variable-length matches and aggregation.

use std::hint::black_box;

use criterion::Criterion;
use petgraph::Graph;
use petgraph_decypher::{EdgeData, NodeData, Parameters, PetgraphCypherMut, Query, Value};

/// The number of `Person` nodes in the benchmark graph.
const PEOPLE: i64 = 1_000;

/// A graph of [`PEOPLE`] persons in 10 cities, each person knowing the next
/// three, so that two-hop and variable-length matches fan out.
fn social_graph() -> Graph<NodeData, EdgeData> {
    let mut graph = Graph::new();
    let params = Parameters::from([("n".to_owned(), Value::from(PEOPLE))]);
    graph
        .cypher_mut_params(
            "UNWIND range(0, $n - 1) AS i \
             CREATE (:Person {id: i, city: i % 10, age: 20 + i % 50})",
            &params,
        )
        .expect("the people are created");
    graph
        .cypher_mut_params(
            "MATCH (a:Person), (b:Person) \
             WHERE b.id > a.id AND b.id <= a.id + 3 \
             CREATE (a)-[:KNOWS]->(b)",
            &params,
        )
        .expect("the friendships are created");

    graph
}

/// Benchmarks one read-only query, prepared once, on `graph`.
fn bench_query(
    criterion: &mut Criterion,
    name: &str,
    graph: &Graph<NodeData, EdgeData>,
    text: &str,
) {
    let query = Query::new(text).expect("the benchmark query prepares");
    let params = Parameters::new();
    criterion.bench_function(name, |b| {
        b.iter(|| {
            query
                .execute(black_box(graph), &params)
                .expect("the query runs")
        });
    });
}

/// Runs every benchmark in this file with criterion's command-line flags.
fn main() {
    let mut criterion = Criterion::default().configure_from_args();
    let graph = social_graph();

    bench_query(
        &mut criterion,
        "lookup by property",
        &graph,
        "MATCH (p:Person {id: 500}) RETURN p",
    );
    bench_query(
        &mut criterion,
        "two-hop expansion",
        &graph,
        "MATCH (a:Person {id: 0})-[:KNOWS]->()-[:KNOWS]->(c) RETURN count(c)",
    );
    bench_query(
        &mut criterion,
        "variable-length match",
        &graph,
        "MATCH (a:Person {id: 0})-[:KNOWS*1..4]->(c) RETURN count(c)",
    );
    bench_query(
        &mut criterion,
        "aggregation by city",
        &graph,
        "MATCH (p:Person) RETURN p.city AS city, count(*) AS n, avg(p.age) AS age ORDER BY city",
    );
    bench_query(
        &mut criterion,
        "cartesian with limit",
        &graph,
        "MATCH (a:Person), (b:Person) RETURN a, b LIMIT 10",
    );

    criterion.final_summary();
}

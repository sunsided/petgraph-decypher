//! Fuzzes query text: every input is prepared, and run against a small graph
//! when it prepares. Any input must give a result or an error. A panic or a
//! stack overflow is a bug.
//!
//! Inputs that ask for huge results (`range(1, 10^12)`, deep cartesian
//! products) can exceed libFuzzer's memory or time limit: the engine has no
//! resource limits. Report such a finding only when a small query causes it.

#![no_main]
#![forbid(unsafe_code)]

use libfuzzer_sys::fuzz_target;
use petgraph::Graph;
use petgraph_decypher::{EdgeData, NodeData, Parameters, Query, Value, build_graph_from_cypher};

/// The graph each query runs on: labels, properties, a self-loop and a cycle,
/// so that patterns and functions find something to match.
const GRAPH: &str = "CREATE (a:A {id: 1, name: 'a', xs: [1, 2]})-[:R {w: 1}]->(b:B {id: 2}), \
                     (b)-[:S]->(c:A:C {id: 3, f: 1.5}), (c)-[:R]->(a), (b)-[:T]->(b)";

fuzz_target!(|data: &[u8]| {
    let Ok(text) = std::str::from_utf8(data) else {
        return;
    };
    let Ok(query) = Query::new(text) else {
        return;
    };

    let mut graph: Graph<NodeData, EdgeData> =
        build_graph_from_cypher(GRAPH).expect("the fixed graph builds");
    let params: Parameters = query
        .parameters()
        .map(|name| (name.to_owned(), Value::from(1)))
        .collect();
    let before = format!("{graph:?}");
    if query.execute_mut(&mut graph, &params).is_err() {
        // A failed query leaves the graph unchanged.
        assert_eq!(
            format!("{graph:?}"),
            before,
            "a failed query changed the graph"
        );
    }
});

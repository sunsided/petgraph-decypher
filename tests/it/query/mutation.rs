//! Updating clauses: CREATE, DELETE, MERGE, SET and REMOVE, and the rejection of updates in read-only calls.

use petgraph::Graph;
use petgraph::stable_graph::StableGraph;
use petgraph_decypher::{
    CypherEdge, CypherError, CypherNode, EdgeData, NodeData, PetgraphCypher, PetgraphCypherMut,
    Value, build_graph_from_cypher, build_graph_from_cypher_typed,
};
use std::collections::{BTreeSet, HashMap};

use super::{CustomEdge, CustomNode, column, params, strings};

#[test]
fn query_mut_create_single_node() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    g.cypher_mut(r#"CREATE (n:Person {name: "Alice"})"#)
        .unwrap();
    assert_eq!(g.node_count(), 1);
}

#[test]
fn query_mut_create_two_nodes_with_edge() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    g.cypher_mut(r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#)
        .unwrap();
    assert_eq!(g.node_count(), 2);
    assert_eq!(g.edge_count(), 1);
}

#[test]
fn query_mut_create_multiple_clauses() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    g.cypher_mut(r#"CREATE (a:Person {name: "Alice"})"#)
        .unwrap();
    g.cypher_mut(r#"CREATE (b:Person {name: "Bob"})"#).unwrap();
    assert_eq!(g.node_count(), 2);
}

#[test]
fn query_mut_create_returns_rows() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    let result = g.cypher_mut("CREATE (n:X {v: 1}) RETURN n.v").unwrap();
    assert_eq!(result.columns(), ["n.v"]);
    assert_eq!(column(&result, "n.v"), [Value::from(1)]);
    assert_eq!(g.node_count(), 1);
}

#[test]
fn query_mut_delete_node() {
    let mut g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    // Alice has an edge, so need DETACH DELETE
    g.cypher_mut(r#"MATCH (n) WHERE n.name = "Alice" DETACH DELETE n"#)
        .unwrap();
    assert_eq!(g.node_count(), 1);
    assert_eq!(g.edge_count(), 0);
}

#[test]
fn query_mut_detach_delete() {
    let mut g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})-[:KNOWS]->(c:Person {name: "Charlie"})"#,
    )
    .unwrap();

    // Bob has two edges
    g.cypher_mut(r#"MATCH (n) WHERE n.name = "Bob" DETACH DELETE n"#)
        .unwrap();
    assert_eq!(g.node_count(), 2);
    assert_eq!(g.edge_count(), 0);
}

const FIVE_NODES: &str =
    "CREATE (n0 {id: 0}), (n1 {id: 1}), (n2 {id: 2}), (n3 {id: 3}), (n4 {id: 4})
     CREATE (n0)-[:R]->(n1), (n1)-[:R]->(n3), (n3)-[:R]->(n4), (n4)-[:R]->(n2)";

fn id(node: &NodeData) -> i64 {
    match node.properties.get("id") {
        Some(Value::Integer(i)) => *i,
        other => panic!("expected integer id, got {other:?}"),
    }
}

#[test]
fn query_mut_delete_several_nodes_keeps_survivors_intact() {
    let mut g = build_graph_from_cypher(FIVE_NODES).unwrap();

    g.cypher_mut("MATCH (n) WHERE n.id IN [0, 2] DETACH DELETE n")
        .unwrap();

    let ids: BTreeSet<i64> = g.node_weights().map(id).collect();
    assert_eq!(ids, BTreeSet::from([1, 3, 4]));
    let edges: BTreeSet<(i64, i64)> = g
        .edge_indices()
        .map(|e| g.edge_endpoints(e).unwrap())
        .map(|(s, t)| (id(&g[s]), id(&g[t])))
        .collect();
    assert_eq!(edges, BTreeSet::from([(1, 3), (3, 4)]));
}

#[test]
fn query_mut_delete_several_nodes_on_stable_graph_keeps_indices() {
    let mut g: StableGraph<NodeData, EdgeData> = StableGraph::new();
    g.cypher_mut(FIVE_NODES).unwrap();
    let before: HashMap<i64, _> = g.node_indices().map(|n| (id(&g[n]), n)).collect();

    g.cypher_mut("MATCH (n) WHERE n.id IN [0, 2] DETACH DELETE n")
        .unwrap();

    let after: HashMap<i64, _> = g.node_indices().map(|n| (id(&g[n]), n)).collect();
    assert_eq!(after.len(), 3);
    for i in [1, 3, 4] {
        assert_eq!(after[&i], before[&i], "index of node {i} changed");
    }
    let edges: BTreeSet<(i64, i64)> = g
        .edge_indices()
        .map(|e| g.edge_endpoints(e).unwrap())
        .map(|(s, t)| (id(&g[s]), id(&g[t])))
        .collect();
    assert_eq!(edges, BTreeSet::from([(1, 3), (3, 4)]));
}

#[test]
fn query_mut_merge_creates_if_not_found() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    g.cypher_mut(r#"MERGE (n:Person {name: "Alice"})"#).unwrap();
    assert_eq!(g.node_count(), 1);
}

#[test]
fn query_mut_merge_does_not_duplicate() {
    let mut g = build_graph_from_cypher(r#"CREATE (a:Person {name: "Alice"})"#).unwrap();

    // Merge a pattern that matches the existing node (anonymous node with label)
    g.cypher_mut(r#"MERGE (n:Person)"#).unwrap();
    // The existing node matches, so no new node should be created
    assert_eq!(g.node_count(), 1);
}

#[test]
fn query_cypher_rejects_create() {
    let g: Graph<NodeData, EdgeData> = Graph::new();

    let result = g.cypher("CREATE (n:Person) RETURN n");
    assert!(matches!(result, Err(CypherError::InvalidQuery(_))));
}

#[test]
fn query_cypher_rejects_delete() {
    let g: Graph<NodeData, EdgeData> = Graph::new();

    let result = g.cypher("MATCH (n) DELETE n");
    assert!(matches!(result, Err(CypherError::InvalidQuery(_))));
}

#[test]
fn query_cypher_mut_accepts_return_clause() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    let result = g
        .cypher_mut("CREATE (n:Person {name: \"Alice\"}) RETURN n")
        .unwrap();
    let [Value::Node(n)] = column(&result, "n")[..] else {
        panic!("expected one node row");
    };
    assert_eq!(g[n].properties["name"], Value::from("Alice"));
}

#[test]
fn query_mut_set_property() {
    let mut g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    g.cypher_mut(r#"MATCH (n:Person) SET n.age = 30"#).unwrap();
    let result = g.cypher(r#"MATCH (n:Person) RETURN n.age AS age"#).unwrap();
    assert_eq!(column(&result, "age"), [Value::from(30)]);
}

#[test]
fn query_mut_with_parameters() {
    let mut g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    g.cypher_mut_params(
        r#"MATCH (n:Person) WHERE n.name = $name SET n.seen = true"#,
        &params([("name", "Alice".into())]),
    )
    .unwrap();
    let result = g
        .cypher("MATCH (n:Person) RETURN n.name AS name, n.seen AS seen ORDER BY name")
        .unwrap();
    assert_eq!(column(&result, "seen"), [Value::from(true), Value::Null]);

    // Without the parameter the query fails instead of matching nothing.
    let err = g
        .cypher_mut(r#"MATCH (n:Person) WHERE n.name = $name SET n.seen = true"#)
        .unwrap_err();
    assert!(
        matches!(&err, CypherError::InvalidQuery(msg) if msg.contains("name")),
        "{err:?}"
    );
}

#[test]
fn query_mut_remove_property() {
    let mut g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice", age: 30})"#).unwrap();

    g.cypher_mut(r#"MATCH (n:Person) REMOVE n.age"#).unwrap();
    let result = g.cypher(r#"MATCH (n:Person) RETURN n.age AS age"#).unwrap();
    assert_eq!(column(&result, "age"), [Value::Null]);
}

#[test]
fn query_mut_set_labels() {
    let mut g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();
    g.cypher_mut(r#"MATCH (n:Person) SET n:Employee"#).unwrap();
    let result = g
        .cypher(r#"MATCH (n:Employee) RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_mut_remove_labels() {
    let mut g = build_graph_from_cypher(r#"CREATE (n:Person:Employee {name: "Alice"})"#).unwrap();
    g.cypher_mut(r#"MATCH (n) REMOVE n:Employee"#).unwrap();
    let result = g.cypher(r#"MATCH (n:Employee) RETURN n"#).unwrap();
    assert!(result.is_empty());
    let node = g.node_indices().next().unwrap();
    assert_eq!(g[node].labels, ["Person"]);
}

#[test]
fn query_mut_set_labels_with_custom_weights() {
    let mut g = build_graph_from_cypher_typed::<CustomNode, CustomEdge>(
        r#"CREATE (:Person {name: "Alice", age: 30})-[:KNOWS]->(:Person {name: "Bob"})"#,
    )
    .unwrap();
    g.cypher_mut(
        r#"MATCH (n {name: "Alice"})-[r:KNOWS]->() SET n:Employee, r.since = 2020 REMOVE n.age"#,
    )
    .unwrap();

    let alice = g
        .node_weights()
        .find(|n| n.property("name") == Some(&Value::from("Alice")))
        .unwrap();
    assert!(alice.has_label("Employee"));
    assert_eq!(alice.property("age"), None);
    let edge = g.edge_indices().next().unwrap();
    assert_eq!(g[edge].property("since"), Some(&Value::from(2020)));
}

#[test]
fn query_mut_merge_on_create() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();

    g.cypher_mut(r#"MERGE (n:Person {name: "Alice"}) ON CREATE SET n.created = true"#)
        .unwrap();
    let result = g
        .cypher(r#"MATCH (n:Person) RETURN n.created AS created"#)
        .unwrap();
    assert_eq!(column(&result, "created"), [Value::from(true)]);
}

#[test]
fn query_mut_merge_on_match() {
    let mut g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    g.cypher_mut(r#"MERGE (n:Person {name: "Alice"}) ON MATCH SET n.seen = true"#)
        .unwrap();
    let result = g
        .cypher(r#"MATCH (n:Person) RETURN n.seen AS seen"#)
        .unwrap();
    assert_eq!(column(&result, "seen"), [Value::from(true)]);
    assert_eq!(g.node_count(), 1);
}

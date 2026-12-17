//! MATCH patterns: nodes, relationships, multi-hop paths, cartesian products and OPTIONAL MATCH.

use petgraph::Graph;
use petgraph_decypher::{
    EdgeData, NodeData, PetgraphCypher, Value, build_graph_from_cypher,
    build_graph_from_cypher_typed,
};

use super::{CustomEdge, CustomNode, column, strings};

#[test]
fn query_match_all_nodes() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g.cypher("MATCH (n) RETURN n.name AS name").unwrap();
    assert_eq!(result.len(), 2);
}

#[test]
fn query_match_all_nodes_with_custom_weights() {
    let g = build_graph_from_cypher_typed::<CustomNode, CustomEdge>(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g.cypher("MATCH (n:Person) RETURN n.name AS name").unwrap();
    assert_eq!(result.columns(), ["name"]);
    let mut names = strings(&result, "name");
    names.sort();
    assert_eq!(names, ["Alice", "Bob"]);
}

#[test]
fn query_match_relationship_with_custom_weights() {
    let g = build_graph_from_cypher_typed::<CustomNode, CustomEdge>(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS {since: 2020}]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher("MATCH (a)-[r:KNOWS]->(b) RETURN r.since AS since, b.name AS name")
        .unwrap();
    assert_eq!(result.columns(), ["since", "name"]);
    assert_eq!(column(&result, "since"), [Value::from(2020)]);
    assert_eq!(strings(&result, "name"), ["Bob"]);
}

#[test]
fn query_match_with_label_filter() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Dog {name: "Rex"})"#,
    )
    .unwrap();

    let result = g.cypher("MATCH (n:Person) RETURN n.name AS name").unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_match_relationship() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher("MATCH (a)-[r:KNOWS]->(b) RETURN a.name AS a_name, b.name AS b_name")
        .unwrap();
    assert_eq!(strings(&result, "a_name"), ["Alice"]);
    assert_eq!(strings(&result, "b_name"), ["Bob"]);
}

#[test]
fn query_match_no_matching_edges() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g.cypher("MATCH (a)-[r:HATES]->(b) RETURN a.name").unwrap();
    assert!(result.is_empty());
}

#[test]
fn query_match_two_hop_path() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})-[:KNOWS]->(c:Person {name: "Charlie"})"#,
    )
    .unwrap();

    let result = g
        .cypher("MATCH (a)-[:KNOWS]->(b)-[:KNOWS]->(c) RETURN a.name AS a_name, c.name AS c_name")
        .unwrap();
    assert_eq!(strings(&result, "a_name"), ["Alice"]);
    assert_eq!(strings(&result, "c_name"), ["Charlie"]);
}

#[test]
fn query_match_chain_partial() {
    let g = build_graph_from_cypher(r#"CREATE (a)-[:E]->(b)-[:E]->(c)-[:E]->(d)"#).unwrap();

    // Match two hops: there are 2 such paths in a 4-node chain: a→b→c and b→c→d
    let result = g.cypher("MATCH (a)-[:E]->(b)-[:E]->(c) RETURN a").unwrap();
    assert_eq!(result.len(), 2);
}

#[test]
fn query_match_multiple_patterns_cartesian() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher("MATCH (a:Person), (b:Person) RETURN a.name, b.name")
        .unwrap();
    assert_eq!(result.columns(), ["a.name", "b.name"]);
    // 2 persons × 2 persons = 4 combinations
    assert_eq!(result.len(), 4);
}

#[test]
fn query_optional_match() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (a:Person {name: "Alice"}) OPTIONAL MATCH (a)-[:HATES]->(b) RETURN a.name AS a_name, b.name AS b_name"#)
        .unwrap();
    assert_eq!(strings(&result, "a_name"), ["Alice"]);
    assert_eq!(column(&result, "b_name"), [Value::Null]);
}

#[test]
fn query_empty_graph() {
    let g: Graph<NodeData, EdgeData> = Graph::new();

    let result = g.cypher("MATCH (n) RETURN n").unwrap();
    assert!(result.is_empty());
}

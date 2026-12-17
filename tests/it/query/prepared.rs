//! Prepared queries: parse once, run many times with parameters.

use petgraph::Graph;
use petgraph_decypher::{
    CypherError, EdgeData, NodeData, PetgraphCypher, Query, Value, build_graph_from_cypher,
};

use super::{column, params, strings};

#[test]
fn query_prepared_executes_with_different_parameters() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice", age: 30})
           CREATE (b:Person {name: "Bob", age: 25})"#,
    )
    .unwrap();

    let query = Query::new("MATCH (n:Person) WHERE n.name = $name RETURN n.age AS age").unwrap();
    assert!(query.is_read_only());

    let alice = query
        .execute(&g, &params([("name", "Alice".into())]))
        .unwrap();
    assert_eq!(column(&alice, "age"), [Value::from(30)]);
    let bob = query
        .execute(&g, &params([("name", "Bob".into())]))
        .unwrap();
    assert_eq!(column(&bob, "age"), [Value::from(25)]);
}

#[test]
fn query_prepared_mutating_query_runs_with_execute_mut() {
    let mut g: Graph<NodeData, EdgeData> = Graph::new();
    let create = Query::new("CREATE (:Person {name: $name})").unwrap();
    assert!(!create.is_read_only());

    for name in ["Alice", "Bob"] {
        create
            .execute_mut(&mut g, &params([("name", name.into())]))
            .unwrap();
    }
    assert!(matches!(
        create.execute(&g, &params([("name", "Carol".into())])),
        Err(CypherError::InvalidQuery(_))
    ));

    let result = g
        .cypher("MATCH (p:Person) RETURN p.name AS name ORDER BY name")
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice", "Bob"]);
}

//! WHERE filters: comparisons, string operators, null checks, IN and NOT.

use petgraph_decypher::{PetgraphCypher, Value, build_graph_from_cypher};

use super::{column, params, strings};

#[test]
fn query_where_filter() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})
           CREATE (c:Person {name: "Charlie"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name = "Alice" RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_where_with_and() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice", age: 30})
           CREATE (b:Person {name: "Bob", age: 25})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name = "Alice" AND n.age = 30 RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(result.len(), 1);
}

#[test]
fn query_where_with_parameters() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice", age: 30})
           CREATE (b:Person {name: "Bob", age: 25})"#,
    )
    .unwrap();

    let params = params([("name", "Alice".into()), ("min_age", 30.into())]);
    let result = g
        .cypher_params(
            "MATCH (n:Person) WHERE n.name = $name AND n.age >= $min_age RETURN n.name AS name",
            &params,
        )
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_where_no_match() {
    let g = build_graph_from_cypher(r#"CREATE (a:Person {name: "Alice"})"#).unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name = "Nobody" RETURN n.name"#)
        .unwrap();
    assert!(result.is_empty());
}

#[test]
fn query_where_lt_gt() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice", age: 30})
           CREATE (b:Person {name: "Bob", age: 25})
           CREATE (c:Person {name: "Charlie", age: 35})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.age > 25 RETURN n.name AS name ORDER BY name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice", "Charlie"]);
}

#[test]
fn query_where_not_eq() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name <> "Alice" RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Bob"]);
}

#[test]
fn query_where_le_ge() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {age: 30})
           CREATE (b:Person {age: 25})
           CREATE (c:Person {age: 35})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.age >= 25 AND n.age <= 30 RETURN n"#)
        .unwrap();
    assert_eq!(result.len(), 2);
}

#[test]
fn query_where_starts_with() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name STARTS WITH "Al" RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_where_ends_with() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name ENDS WITH "ce" RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_where_contains() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name CONTAINS "li" RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_where_is_null() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {age: 25})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name IS NULL RETURN n.age AS age"#)
        .unwrap();
    assert_eq!(column(&result, "age"), [Value::from(25)]);
}

#[test]
fn query_where_is_not_null() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {age: 25})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name IS NOT NULL RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_where_in() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})
           CREATE (c:Person {name: "Charlie"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE n.name IN ["Alice", "Bob"] RETURN n.name AS name ORDER BY name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice", "Bob"]);
}

#[test]
fn query_where_not() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r#"MATCH (n:Person) WHERE NOT n.name = "Alice" RETURN n.name AS name"#)
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Bob"]);
}

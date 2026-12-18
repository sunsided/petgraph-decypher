//! RETURN projections: property access, columns, ORDER BY, SKIP and LIMIT, DISTINCT, functions and UNION.

use petgraph::Graph;
use petgraph_decypher::{
    CypherError, EdgeData, NodeData, Parameters, PetgraphCypher, PetgraphCypherMut, Query, Value,
    build_graph_from_cypher,
};

use super::{column, params, strings};

#[test]
fn query_return_property() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice", age: 30})"#).unwrap();

    let result = g
        .cypher("MATCH (n) RETURN n.name AS name, n.age AS age")
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
    assert_eq!(column(&result, "age"), [Value::from(30)]);
}

#[test]
fn query_return_unaliased_property_column_name() {
    // openCypher names an unaliased column after the expression text.
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g.cypher("MATCH (n) RETURN n.name").unwrap();
    assert_eq!(result.columns(), ["n.name"]);
    assert_eq!(strings(&result, "n.name"), ["Alice"]);
}

#[test]
fn query_return_wildcard() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})-[:KNOWS]->(b:Person {name: "Bob"})"#,
    )
    .unwrap();

    let result = g.cypher("MATCH (a)-[r]->(b) RETURN *").unwrap();
    assert_eq!(result.len(), 1);
    // Wildcard should include all bound variables
    let row = result.rows().next().unwrap();
    let (Some(Value::Node(a)), Some(Value::Relationship(r)), Some(Value::Node(b))) =
        (row.get("a"), row.get("r"), row.get("b"))
    else {
        panic!("expected a, r, b columns, got {:?}", result.columns());
    };
    assert_eq!(g[*a].properties["name"], Value::from("Alice"));
    assert_eq!(g[*r].rel_type, "KNOWS");
    assert_eq!(g[*b].properties["name"], Value::from("Bob"));
}

#[test]
fn query_columns() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g
        .cypher("MATCH (n) RETURN n.name AS name, n.age AS age")
        .unwrap();
    assert_eq!(result.columns(), ["name", "age"]);
}

const THREE_AGES: &str = r#"CREATE (a:Person {name: "Alice", age: 30})
           CREATE (b:Person {name: "Bob", age: 25})
           CREATE (c:Person {name: "Charlie", age: 35})"#;

#[test]
fn query_order_by_asc() {
    let g = build_graph_from_cypher(THREE_AGES).unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN n.name AS name ORDER BY n.age")
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Bob", "Alice", "Charlie"]);
}

#[test]
fn query_order_by_desc() {
    let g = build_graph_from_cypher(THREE_AGES).unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN n.name AS name ORDER BY n.age DESC")
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Charlie", "Alice", "Bob"]);
}

#[test]
fn query_limit() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})
           CREATE (c:Person {name: "Charlie"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN n.name AS name LIMIT 2")
        .unwrap();
    assert_eq!(result.len(), 2);
}

#[test]
fn query_skip() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})
           CREATE (c:Person {name: "Charlie"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN n.name AS name SKIP 1")
        .unwrap();
    assert_eq!(result.len(), 2);
}

#[test]
fn query_skip_and_limit() {
    let g = build_graph_from_cypher(
        r#"CREATE (a:Person {name: "Alice"})
           CREATE (b:Person {name: "Bob"})
           CREATE (c:Person {name: "Charlie"})
           CREATE (d:Person {name: "David"})"#,
    )
    .unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN n.name AS name ORDER BY name SKIP 1 LIMIT 2")
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Bob", "Charlie"]);
}

#[test]
fn query_distinct() {
    let g = build_graph_from_cypher(
        r"CREATE (a:Person {age: 30})
           CREATE (b:Person {age: 30})
           CREATE (c:Person {age: 25})",
    )
    .unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN DISTINCT n.age AS age ORDER BY age")
        .unwrap();
    assert_eq!(column(&result, "age"), [Value::from(25), Value::from(30)]);
}

#[test]
fn query_function_tostring() {
    let g = build_graph_from_cypher(r"CREATE (n:Person {age: 30})").unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN toString(n.age) AS s")
        .unwrap();
    assert_eq!(strings(&result, "s"), ["30"]);
}

#[test]
fn query_function_to_upper() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN toUpper(n.name) AS name")
        .unwrap();
    assert_eq!(strings(&result, "name"), ["ALICE"]);
}

#[test]
fn query_function_size() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g
        .cypher(r"MATCH (n:Person) RETURN size(n.name) AS len")
        .unwrap();
    assert_eq!(column(&result, "len"), [Value::from(5)]);
}

#[test]
fn query_return_parameter_value() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g
        .cypher_params(
            r"MATCH (n:Person) RETURN $requested_name AS name LIMIT 1",
            &params([("requested_name", "Alice".into())]),
        )
        .unwrap();
    assert_eq!(strings(&result, "name"), ["Alice"]);
}

#[test]
fn query_function_argument_parameter() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g
        .cypher_params(
            r"MATCH (n:Person) RETURN toUpper($name) AS upper LIMIT 1",
            &params([("name", "Alice".into())]),
        )
        .unwrap();
    assert_eq!(strings(&result, "upper"), ["ALICE"]);
}

#[test]
fn query_missing_parameter_returns_error() {
    let g = build_graph_from_cypher(r#"CREATE (n:Person {name: "Alice"})"#).unwrap();

    let result = g.cypher_params(
        "MATCH (n:Person) WHERE n.name = $name RETURN n",
        &Parameters::new(),
    );
    assert!(
        matches!(&result, Err(CypherError::InvalidQuery(msg)) if msg.contains("name")),
        "{result:?}"
    );
}

#[test]
fn query_union_branches_read_their_own_parameters() {
    let g = Graph::<NodeData, EdgeData>::new();
    let q = Query::new("RETURN $a AS x UNION ALL RETURN $b AS x UNION ALL RETURN $a AS x").unwrap();
    assert_eq!(q.parameters().collect::<Vec<_>>(), ["a", "b"]);

    let params = Parameters::from([
        ("a".to_string(), Value::from(1)),
        ("b".to_string(), Value::from(2)),
    ]);
    let r = q.execute(&g, &params).unwrap();
    assert_eq!(
        column(&r, "x"),
        vec![Value::from(1), Value::from(2), Value::from(1)]
    );

    let distinct = Query::new("RETURN $a AS x UNION RETURN $a AS x").unwrap();
    let r = distinct.execute(&g, &params).unwrap();
    assert_eq!(column(&r, "x"), vec![Value::from(1)]);
}

#[test]
fn query_union_missing_parameter_in_later_branch_is_an_error() {
    let g = Graph::<NodeData, EdgeData>::new();
    let q = Query::new("RETURN 1 AS x UNION RETURN $b AS x").unwrap();
    let err = q
        .execute(&g, &Parameters::from([("a".to_string(), Value::from(1))]))
        .unwrap_err();
    assert!(
        matches!(&err, CypherError::InvalidQuery(m) if m.contains('b')),
        "{err:?}"
    );
}

#[test]
fn query_union_branch_matches_in_its_own_scope() {
    let mut g = build_graph_from_cypher("CREATE (:A {v: 1}), (:B {v: 2})").unwrap();
    g.cypher_mut("MATCH (n:A) SET n.seen = true").unwrap();
    let r = g
        .cypher("MATCH (n:A) RETURN n.v AS v UNION ALL MATCH (n:B) WHERE n.v = $v RETURN n.v AS v")
        .err();
    // A missing $v fails before any branch runs.
    assert!(r.is_some());
    let r = g
        .cypher_params(
            "MATCH (n:A) RETURN n.v AS v UNION ALL MATCH (n:B) WHERE n.v = $v RETURN n.v AS v",
            &Parameters::from([("v".to_string(), Value::from(2))]),
        )
        .unwrap();
    assert_eq!(column(&r, "v"), vec![Value::from(1), Value::from(2)]);
}

#[test]
fn query_mut_merge_with_null_property_is_an_error() {
    let mut g = build_graph_from_cypher("CREATE (:A)").unwrap();
    let p = params([("e", Value::Null)]);
    for query in [
        "MERGE (u:User {email: $e}) RETURN u",
        "MATCH (a:A) MERGE (a)-[:R {k: $e}]->(:B)",
    ] {
        assert!(
            g.cypher_mut_params(query, &p).is_err(),
            "{query} should fail"
        );
    }
    assert_eq!((g.node_count(), g.edge_count()), (1, 0));
}

#[test]
fn query_count_distinct_dedupes_equivalent_values() {
    let g = Graph::<NodeData, EdgeData>::new();
    let r = g
        .cypher(
            "UNWIND [1, 1.0, 2, null, 2, 3] AS x \
             RETURN count(DISTINCT x) AS c, collect(DISTINCT x) AS l",
        )
        .unwrap();
    assert_eq!(column(&r, "c"), vec![Value::from(3)]);
    assert_eq!(column(&r, "l"), vec![Value::from(vec![1, 2, 3])]);
}

#[test]
fn query_numeric_functions_handle_edge_values() {
    let g = Graph::<NodeData, EdgeData>::new();
    let r = g
        .cypher(
            "RETURN round(0.49999999999999994) AS a, round(4503599627370497.0) AS b, \
             round(2.5) AS c, toInteger(1e30) AS d, toIntegerOrNull('1e30') AS e, \
             toInteger(-2.7) AS f",
        )
        .unwrap();
    let row = r.rows().next().unwrap();
    assert_eq!(row.get("a"), Some(&Value::from(0.0)));
    assert_eq!(row.get("b"), Some(&Value::from(4_503_599_627_370_497.0)));
    assert_eq!(row.get("c"), Some(&Value::from(3.0)));
    // Saturates like a Java cast, as Neo4j does.
    assert_eq!(row.get("d"), Some(&Value::from(i64::MAX)));
    assert_eq!(row.get("e"), Some(&Value::Null));
    // A string too large for an integer is an error, as in Neo4j.
    assert!(matches!(
        g.cypher("RETURN toInteger('1e30') AS v"),
        Err(CypherError::TypeMismatch(_))
    ));
    assert_eq!(row.get("f"), Some(&Value::from(-2)));
}

#[test]
fn query_percentile_disc_returns_an_input_value() {
    let g = Graph::<NodeData, EdgeData>::new();
    let r = g
        .cypher("UNWIND [9007199254740993, 1] AS x RETURN percentileDisc(x, 1.0) AS p")
        .unwrap();
    assert_eq!(
        column(&r, "p"),
        vec![Value::from(9_007_199_254_740_993_i64)]
    );
}

#[test]
fn query_mut_rejects_mixed_type_list_properties() {
    let mut g = Graph::<NodeData, EdgeData>::new();
    assert!(matches!(
        g.cypher_mut("CREATE (:M {x: [1, 'a']})"),
        Err(CypherError::TypeMismatch(_))
    ));
    g.cypher_mut("CREATE (n:M {x: [1, 2.5]}) SET n.y = ['a', 'b'], n.e = []")
        .unwrap();
    assert!(g.cypher_mut("MATCH (n:M) SET n.z = [true, 1]").is_err());
}

#[test]
fn query_rand_is_a_float_in_unit_interval() {
    let g = Graph::<NodeData, EdgeData>::new();
    let r = g
        .cypher("UNWIND range(1, 100) AS i RETURN rand() AS r")
        .unwrap();
    let values: Vec<f64> = column(&r, "r")
        .into_iter()
        .map(|v| match v {
            Value::Float(f) => f,
            other => panic!("expected a float, got {other:?}"),
        })
        .collect();
    assert!(values.iter().all(|f| (0.0..1.0).contains(f)));
    assert!(values.windows(2).any(|w| w[0].total_cmp(&w[1]).is_ne()));
}

#[test]
fn query_rejects_pattern_syntax_the_engine_would_ignore() {
    let g = build_graph_from_cypher("CREATE (:P {a: 1})-[:K {w: 1}]->(:P {a: 2})").unwrap();
    for query in [
        "MATCH p = shortestPath((a)-[*]-(b)) RETURN p",
        "MATCH p = allShortestPaths((a)-[*]-(b)) RETURN p",
        "MATCH p = SHORTEST 1 (a)-[*]-(b) RETURN p",
        "MATCH (a) ((x)-[:K]->(y)){1,2} (b) RETURN b",
        "MATCH (a)-[:K]->{1,2}(b) RETURN b",
        "MATCH ACYCLIC (a)-[*]-(b) RETURN b",
        "MATCH REPEATABLE ELEMENTS (a)-[*]-(b) RETURN b",
        "EXPLAIN MATCH (n) RETURN n",
        "{ RETURN 1 AS x }",
        "{ RETURN 1 AS x } UNION { RETURN 2 AS x }",
        "RETURN 1 AS x UNION { RETURN 2 AS x NEXT RETURN x }",
        "RETURN 1 AS x NEXT RETURN x",
    ] {
        assert!(
            matches!(g.cypher(query), Err(CypherError::Unsupported(_))),
            "{query} should be rejected"
        );
    }
    // The same words elsewhere are fine.
    for query in [
        "MATCH (shortestPath:P) WHERE shortestPath.a > 1 RETURN shortestPath",
        "RETURN [(a)-[r]->(b) WHERE r.w > 0 | b.a] AS bs",
    ] {
        assert!(g.cypher(query).is_ok(), "{query} should run");
    }
}

#[test]
fn inline_pattern_where_filters_matches() {
    let g = build_graph_from_cypher("CREATE (:P {a: 1})-[:K {w: 1}]->(:P {a: 2})").unwrap();
    let count = |query: &str| g.cypher(query).unwrap().rows().count();
    assert_eq!(count("MATCH (n:P WHERE n.a > 1) RETURN n"), 1);
    assert_eq!(count("MATCH (a)-[r:K WHERE r.w > 1]->(b) RETURN b"), 0);
    assert_eq!(count("MATCH (a WHERE a.a < b.a)-->(b) RETURN b"), 1);
    let r = g
        .cypher("RETURN [(a)-[r WHERE r.w >= 1]->(b) | b.a] AS bs")
        .unwrap();
    assert_eq!(
        r.rows().next().unwrap().get("bs"),
        Some(&Value::List(vec![Value::from(2)]))
    );
}

/// `CREATE` and `MERGE` create static and `$(…)` labels and types.
#[test]
fn query_mut_creates_dynamic_labels_and_types() {
    let mut g = Graph::<NodeData, EdgeData>::new();
    let p = params([
        ("l", Value::from("Q")),
        ("ls", Value::from(vec!["A", "B"])),
        ("t", Value::from("T")),
    ]);
    let r = g
        .cypher_mut_params(
            "CREATE (n:X&$($l):$($ls))-[r:$($t)]->(m) RETURN labels(n) AS l, type(r) AS t",
            &p,
        )
        .unwrap();
    assert_eq!(column(&r, "l"), vec![Value::from(vec!["X", "Q", "A", "B"])]);
    assert_eq!(column(&r, "t"), vec![Value::from("T")]);
    let r = g
        .cypher_mut_params("MERGE (n:$($l)) RETURN count(n) AS c", &p)
        .unwrap();
    assert_eq!(
        column(&r, "c"),
        vec![Value::from(1)],
        "MERGE matches the node"
    );
    g.cypher_mut_params("MERGE (n:$(['M', 'N']))", &p).unwrap();
    let r = g.cypher("MATCH (n:M:N) RETURN count(n) AS c").unwrap();
    assert_eq!(
        column(&r, "c"),
        vec![Value::from(1)],
        "MERGE creates the node"
    );
}

/// Label expressions that do not name the labels to create are errors,
/// also when `MERGE` would find a match, and also for an empty or `null`
/// dynamic label.
#[test]
fn query_mut_rejects_labels_create_cannot_create() {
    let mut g = Graph::<NodeData, EdgeData>::new();
    g.cypher_mut("CREATE (:A), (:B)").unwrap();
    let p = params([("e", Value::from("")), ("two", Value::from(vec!["T", "U"]))]);
    for query in [
        "CREATE (n:A|B) RETURN n",
        "MERGE (n:A|B) RETURN n",
        "MERGE (n:!A) RETURN n",
        "CREATE (n:$any(['A'])) RETURN n",
        "CREATE (n:$($e)) RETURN n",
        "CREATE ()-[:$($two)]->()",
        "CREATE ()-[:$any('T')]->()",
    ] {
        assert!(
            matches!(
                g.cypher_mut_params(query, &p),
                Err(CypherError::InvalidQuery(_))
            ),
            "{query} should be rejected"
        );
    }
    assert!(matches!(
        g.cypher_mut("CREATE (n:$(null))"),
        Err(CypherError::TypeMismatch(_))
    ));
    assert_eq!(g.node_count(), 2);
}

#[test]
fn dynamic_any_and_all_labels_and_types() {
    let g = build_graph_from_cypher("CREATE (:P)-[:K]->(:Q)-[:L]->(:P:Q)").unwrap();
    let count = |query: &str| g.cypher(query).unwrap().rows().count();
    assert_eq!(count("MATCH (n:$any(['P', 'X'])) RETURN n"), 2);
    assert_eq!(count("MATCH (n:$all(['P', 'Q'])) RETURN n"), 1);
    assert_eq!(count("MATCH ()-[r:$any(['K', 'L'])]->() RETURN r"), 2);
    assert_eq!(count("MATCH ()-[r:$all(['K', 'L'])]->() RETURN r"), 0);
    assert_eq!(count("MATCH ()-[r:$(['K'])]->() RETURN r"), 1);
}

#[test]
fn set_and_remove_dynamic_labels_and_keys() {
    let mut g = build_graph_from_cypher("CREATE (:P {a: 1, b: 2})").unwrap();
    let p = params([("l", Value::from("Q")), ("k", Value::from("a"))]);
    g.cypher_mut_params("MATCH (n:P) SET n:$($l):$(['R', 'S'])", &p)
        .unwrap();
    let labels = g.cypher("MATCH (n) RETURN labels(n) AS l").unwrap();
    assert_eq!(
        labels.rows().next().unwrap().get("l"),
        Some(&Value::List(
            ["P", "Q", "R", "S"].into_iter().map(Value::from).collect()
        ))
    );
    g.cypher_mut_params("MATCH (n) REMOVE n:$($l), n[$k]", &p)
        .unwrap();
    let r = g
        .cypher("MATCH (n) RETURN labels(n) AS l, keys(n) AS k")
        .unwrap();
    let row = r.rows().next().unwrap();
    assert_eq!(
        row.get("l"),
        Some(&Value::List(
            ["P", "R", "S"].into_iter().map(Value::from).collect()
        ))
    );
    assert_eq!(row.get("k"), Some(&Value::List(vec![Value::from("b")])));
}

/// A property map can read a node that the same pattern binds earlier, in a
/// node, a relationship and a variable-length relationship.
#[test]
fn query_property_map_reads_earlier_pattern_node() {
    let g = build_graph_from_cypher(
        "CREATE (:A {id: 1})-[:R {w: 1}]->(:B {id: 1}), \
                (:A {id: 2})-[:R {w: 3}]->(:B {id: 3}), (:B {id: 2})",
    )
    .unwrap();
    for (query, expected) in [
        ("MATCH (a:A), (b:B {id: a.id}) RETURN count(*) AS c", 2),
        ("MATCH (a:A)-[:R]->(b {id: a.id}) RETURN count(*) AS c", 1),
        ("MATCH (a:A)-[r:R {w: a.id}]->(b) RETURN count(*) AS c", 1),
        (
            "MATCH (a:A)-[:R*1..1 {w: a.id}]->(b) RETURN count(*) AS c",
            1,
        ),
        (
            "MATCH (a:A {id: -(-3) - toInteger('1')}) RETURN count(*) AS c",
            1,
        ),
    ] {
        let r = g.cypher(query).unwrap();
        assert_eq!(column(&r, "c"), [Value::from(expected)], "{query}");
    }

    // A map that reads no pattern variable is evaluated before the search,
    // so its errors surface even when no node can match.
    assert_eq!(
        g.cypher("MATCH (n:Missing {id: 1 / 0}) RETURN n").err(),
        Some(CypherError::DivisionByZero)
    );
}

/// `MERGE` can read a node that its own pattern binds earlier, and it
/// matches the created pattern on the next run.
#[test]
fn query_mut_merge_property_map_reads_earlier_pattern_node() {
    let mut g = Graph::<NodeData, EdgeData>::new();
    for _ in 0..2 {
        g.cypher_mut("MERGE (a:N {id: 7})-[:S]->(c:C {id: a.id})")
            .unwrap();
    }

    assert_eq!((g.node_count(), g.edge_count()), (2, 1));
}

/// A deciding left side of `AND` / `OR` skips the right side, so a guard
/// against division by zero works.
#[test]
fn query_and_or_skip_the_right_side() {
    let g = build_graph_from_cypher("CREATE (:X {d: 0}), (:X {d: 5})").unwrap();
    let r = g
        .cypher("MATCH (n:X) WHERE n.d <> 0 AND 10 / n.d > 1 RETURN n.d AS d")
        .unwrap();
    assert_eq!(column(&r, "d"), [Value::from(5)]);

    let r = g
        .cypher("MATCH (n:X) WHERE n.d = 0 OR 10 / n.d > 1 RETURN n.d AS d ORDER BY d")
        .unwrap();
    assert_eq!(column(&r, "d"), [Value::from(0), Value::from(5)]);
}

/// A variable-length match along a long chain does not overflow the stack of
/// a thread with the default 2 MiB stack.
#[test]
fn query_long_variable_length_match_does_not_overflow_the_stack() {
    const CHAIN: usize = 50_000;
    let search = move || {
        let mut g = Graph::<NodeData, EdgeData>::new();
        let mut prev = g.add_node(NodeData {
            labels: vec!["Start".into()],
            ..NodeData::default()
        });
        for _ in 0..CHAIN {
            let next = g.add_node(NodeData::default());
            g.add_edge(
                prev,
                next,
                EdgeData {
                    rel_type: "R".into(),
                    ..EdgeData::default()
                },
            );
            prev = next;
        }

        g.cypher(&format!(
            "MATCH (:Start)-[*{CHAIN}..]->(b) RETURN count(b) AS c"
        ))
    };
    let handle = std::thread::Builder::new()
        .stack_size(2 << 20)
        .spawn(search)
        .unwrap();
    let r = handle.join().unwrap().unwrap();

    assert_eq!(column(&r, "c"), [Value::from(1)]);
}

/// `LIMIT` stops the match early: rows after the limit are never projected.
/// `SKIP` counts towards the rows the match must find, across input rows.
#[test]
fn query_limit_stops_the_match_early() {
    let g = build_graph_from_cypher("CREATE (:N {id: 1}), (:N {id: 2}), (:N {id: 3})").unwrap();
    // The row with id 2 would divide by zero if it were projected.
    let r = g
        .cypher("MATCH (n:N) RETURN 1 / (n.id - 2) AS x LIMIT 1")
        .unwrap();
    assert_eq!(column(&r, "x"), [Value::from(-1)]);

    let r = g
        .cypher("UNWIND [1, 2] AS i MATCH (n:N) RETURN i, n.id AS id SKIP 2 LIMIT 3")
        .unwrap();
    assert_eq!(
        column(&r, "i"),
        [Value::from(1), Value::from(2), Value::from(2)]
    );
    assert_eq!(
        column(&r, "id"),
        [Value::from(3), Value::from(1), Value::from(2)]
    );
}

/// `UNWIND` of a collected list shares the list between its rows. A copy per
/// row would need about 13 GB here.
#[test]
fn query_unwind_of_a_collected_list_shares_the_list() {
    let g = Graph::<NodeData, EdgeData>::new();
    let r = g
        .cypher(
            "UNWIND range(1, 20000) AS i WITH collect(i) AS xs \
             UNWIND xs AS x RETURN count(x) AS c",
        )
        .unwrap();

    assert_eq!(column(&r, "c"), [Value::from(20_000)]);
}

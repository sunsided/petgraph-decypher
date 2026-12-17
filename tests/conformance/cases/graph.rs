//! Functions on nodes, relationships and paths.
//!
//! Neo4j and petgraph number elements differently, so `id` and `elementId`
//! are checked by their properties, not their values.

use super::pool::{MAPS, NODE, NULL, PATH, REL};
use super::{Case, calls, expr, query, unordered};

pub fn cases() -> Vec<Case> {
    let mut out = vec![
        expr("id", "valueType(id(n))"),
        expr("id", "id(n) = id(n)"),
        expr("id", "id(n) <> id(m)"),
        expr("id", "id(startNode(r)) = id(n)"),
        expr("id", "id(null)"),
        expr("elementId", "valueType(elementId(n))"),
        expr("elementId", "elementId(n) <> elementId(m)"),
        expr("elementId", "elementId(n) <> elementId(r)"),
        expr("elementId", "elementId(null)"),
    ];
    let element: &[&str] = &[NULL, NODE, REL, PATH, "'x'"];
    out.extend(calls("labels", &[element]).into_iter().map(unordered));
    out.extend(calls("type", &[element]));
    out.extend(calls("properties", &[&[NULL, NODE, REL, MAPS[0], "'x'"]]));
    out.extend(
        calls("keys", &[&[NULL, NODE, REL, MAPS[0], "{}", "'x'"]])
            .into_iter()
            .map(unordered),
    );
    for f in ["startNode", "endNode"] {
        out.extend(calls(f, &[element]));
    }
    for f in ["nodes", "relationships", "length"] {
        out.extend(calls(f, &[element]));
    }
    out.push(query(
        "length",
        "MATCH p = (:Person {name: 'Alice'})-[*]->(:Person {name: 'Carol'})\n\
         RETURN length(p) AS v",
    ));
    out.push(query(
        "nodes",
        "MATCH p = (:Person {name: 'Carol'})-[*2]->(x)\n\
         RETURN [x IN nodes(p) | x.name] AS v",
    ));
    out.push(query(
        "relationships",
        "MATCH p = (:Person {name: 'Alice'})-[*2]->(x)\n\
         RETURN [r IN relationships(p) | type(r)] AS v",
    ));
    // Removed in Neo4j 5; kept by the engine.
    out.push(expr("exists", "exists(n.name)"));
    out.push(expr("exists", "exists(n.missing)"));
    out
}

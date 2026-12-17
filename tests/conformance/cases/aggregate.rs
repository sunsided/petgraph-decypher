//! Aggregating functions, over `UNWIND`-ed lists and over the graph.

use super::{Case, query, unordered};

/// Inputs for one-argument aggregates.
const LISTS: &[&str] = &[
    "[]",
    "[null]",
    "[1, 2, 3]",
    "[1.5, 2, null]",
    "['b', 'a']",
    "[1, 'a']",
    "[2, 4, 4, 4, 5, 5, 7, 9]",
    "[true, false]",
    "[[1], [0, 2], null]",
];

pub fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    for f in [
        "count", "sum", "avg", "min", "max", "collect", "stDev", "stDevP", "var", "varP",
    ] {
        for list in LISTS {
            out.push(query(f, &format!("UNWIND {list} AS x\nRETURN {f}(x) AS v")));
        }
        out.push(query(
            f,
            &format!("UNWIND [1, 1, 2] AS x\nRETURN {f}(DISTINCT x) AS v"),
        ));
    }
    out.push(query(
        "count",
        "UNWIND [1, null] AS x\nRETURN count(*) AS v",
    ));
    for f in ["percentileCont", "percentileDisc"] {
        for list in ["[]", "[null]", "[3, 1, 2, 4]", "[1.5, 2, null]", "['a']"] {
            for p in ["0.0", "0.5", "0.33", "1.0", "1.5", "null"] {
                out.push(query(
                    f,
                    &format!("UNWIND {list} AS x\nRETURN {f}(x, {p}) AS v"),
                ));
            }
        }
    }
    out.push(unordered(query(
        "collect",
        "MATCH (n:Person)\nRETURN collect(n.name) AS v",
    )));
    out.push(query("count", "MATCH (n:Person)\nRETURN count(n.age) AS v"));
    out.push(query("avg", "MATCH (n:Person)\nRETURN avg(n.age) AS v"));
    out.push(query("max", "MATCH ()-[r]->()\nRETURN max(type(r)) AS v"));
    out.push(query(
        "sum",
        "MATCH (n:Person)-[r]->(m)\nRETURN n.name AS name, sum(m.age) AS v\nORDER BY name",
    ));
    out
}

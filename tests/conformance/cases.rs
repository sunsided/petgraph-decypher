//! The function conformance cases: every implemented Cypher function, called
//! with combinations of typical, edge-case and wrongly typed arguments.
//!
//! `tests/conformance_record.rs` runs these cases on Neo4j and writes their
//! results into `tests/conformance/features`. Each case is one scenario on
//! the `functions` graph (`graphs/functions/functions.cypher`).

use std::ops::ControlFlow;

use constraint_search::{Domain, Model, Solver, Table};

#[path = "cases/aggregate.rs"]
mod aggregate;
#[path = "cases/conversion.rs"]
mod conversion;
#[path = "cases/cypher25.rs"]
mod cypher25;
#[path = "cases/graph.rs"]
mod graph;
#[path = "cases/list.rs"]
mod list;
#[path = "cases/math.rs"]
mod math;
#[path = "cases/misc.rs"]
mod misc;
#[path = "cases/string.rs"]
mod string;

/// One query, and the function whose behaviour it checks.
#[derive(Debug, Clone)]
pub struct Case {
    pub function: &'static str,
    pub query: String,
    /// Compare lists ignoring element order: for results whose order Neo4j
    /// leaves open, such as `keys(n)` or `collect` over a match.
    pub unordered_lists: bool,
}

/// The families that Neo4j 2026.10 records with `CYPHER 25`: their
/// functions and operators are not in Neo4j 5.26.
pub const CYPHER25: &[&str] = &["cypher25"];

/// The families of cases, each written to `features/<family>.feature`.
pub fn families() -> Vec<(&'static str, Vec<Case>)> {
    vec![
        ("aggregate", aggregate::cases()),
        ("conversion", conversion::cases()),
        ("cypher25", cypher25::cases()),
        ("graph", graph::cases()),
        ("list", list::cases()),
        ("math", math::cases()),
        ("misc", misc::cases()),
        ("string", string::cases()),
    ]
}

/// The `MATCH` that binds the graph variables arguments may use: `n` (Alice),
/// `m` (Bob), `r` (Alice's `KNOWS`), and the path `p` over it.
const GRAPH: &str = "MATCH p = (n:Person {name: 'Alice'})-[r:KNOWS]->(m)";

/// Argument pools: Cypher literals, or the graph variables of [`GRAPH`].
pub mod pool {
    pub const NULL: &str = "null";
    pub const NAN: &str = "0.0 / 0.0";
    pub const INTS: &[&str] = &["0", "1", "-1", "42"];
    pub const FLOATS: &[&str] = &["2.5", "-0.5", "0.0"];
    pub const STRINGS: &[&str] = &["''", "' Abc '", "'42'", "'4.5'", "'true'"];
    pub const BOOLS: &[&str] = &["true", "false"];
    pub const LISTS: &[&str] = &["[]", "[1, null]", "[1, 2, 3]", "['a', 'b']"];
    pub const MAPS: &[&str] = &["{a: 1, b: null}"];
    pub const NODE: &str = "n";
    pub const REL: &str = "r";
    pub const PATH: &str = "p";
}

/// The values of several pools, in order.
pub fn values(parts: &[&[&'static str]]) -> Vec<&'static str> {
    parts.iter().flat_map(|p| p.iter().copied()).collect()
}

/// The query `RETURN <expr> AS v`, under the graph `MATCH` if `expr` names a
/// graph variable.
pub fn expr(function: &'static str, expr: &str) -> Case {
    let query = if uses_graph(expr) {
        format!("{GRAPH}\nRETURN {expr} AS v")
    } else {
        format!("RETURN {expr} AS v")
    };
    Case {
        function,
        query,
        unordered_lists: false,
    }
}

/// A case with a query written out in full.
pub fn query(function: &'static str, query: &str) -> Case {
    Case {
        function,
        query: query.to_owned(),
        unordered_lists: false,
    }
}

/// `case`, compared ignoring the order of list elements.
pub fn unordered(mut case: Case) -> Case {
    case.unordered_lists = true;
    case
}

/// Calls of `function` with every combination of one value per argument from
/// `args`, where at most one argument is `null`.
///
/// The combinations are the solutions of a small constraint problem: one
/// variable per argument whose domain is the indices of its candidate
/// values, and a table constraint per pair of arguments that forbids both
/// being `null`. Further constraints narrow the search the same way.
pub fn calls(function: &'static str, args: &[&[&'static str]]) -> Vec<Case> {
    combinations(args)
        .into_iter()
        .map(|tuple| expr(function, &format!("{function}({})", tuple.join(", "))))
        .collect()
}

/// Every tuple of one value per entry of `args` with at most one `null`,
/// enumerated by `constraint-search`.
pub fn combinations(args: &[&[&'static str]]) -> Vec<Vec<&'static str>> {
    if args.is_empty() {
        return vec![Vec::new()];
    }
    let mut model = Model::<u64>::new();
    let vars: Vec<_> = args
        .iter()
        .map(|values| {
            assert!(
                !values.is_empty() && values.len() <= 64,
                "an argument needs 1 to 64 candidate values"
            );
            model.add_var(u64::range(candidates(values.len())))
        })
        .collect();
    for i in 0..args.len() {
        for j in i + 1..args.len() {
            let allowed = (0..candidates(args[i].len()))
                .flat_map(|a| (0..candidates(args[j].len())).map(move |b| [a, b]))
                .filter(|&[a, b]| {
                    !(args[i][a as usize] == pool::NULL && args[j][b as usize] == pool::NULL)
                });
            model.add(Table::new([vars[i], vars[j]], allowed));
        }
    }
    let mut out = Vec::new();
    let mut solver = Solver::new(&model);
    solver.for_each_solution(
        |_: &constraint_search::Stats| false,
        |domains| {
            let tuple = vars
                .iter()
                .zip(args)
                .map(|(&v, values)| values[domains.value(v).expect("solved") as usize])
                .collect();
            out.push(tuple);
            ControlFlow::Continue(())
        },
    );
    // The search order is the solver's; the feature files want a stable one.
    out.sort_by_key(|tuple: &Vec<&str>| {
        tuple
            .iter()
            .zip(args)
            .map(|(v, values)| values.iter().position(|x| x == v).unwrap_or(0))
            .collect::<Vec<_>>()
    });
    out
}

/// Whether `expr` names one of the graph variables `n`, `m`, `r` or `p`
/// outside a string literal.
fn uses_graph(expr: &str) -> bool {
    let mut in_string = false;
    let mut word = String::new();
    let mut found = false;
    for c in expr.chars().chain([' ']) {
        if c == '\'' {
            in_string = !in_string;
        }
        if !in_string && (c.is_ascii_alphanumeric() || c == '_') {
            word.push(c);
            continue;
        }
        found |= matches!(word.as_str(), "n" | "m" | "r" | "p");
        word.clear();
    }
    found
}

#[test]
fn combinations_allow_at_most_one_null() {
    let tuples = combinations(&[&["null", "1"], &["null", "2"], &["3"]]);
    assert_eq!(
        tuples,
        [
            vec!["null", "2", "3"],
            vec!["1", "null", "3"],
            vec!["1", "2", "3"]
        ]
    );
    assert!(uses_graph("labels(n)"));
    assert!(!uses_graph("toUpper('n')"));
    assert!(!uses_graph("size(nodes)"));
}

/// The number of candidate values of one argument, as the solver's `u32`.
///
/// # Panics
///
/// If `n` exceeds `u32::MAX`; the model asserts at most 64 candidates.
fn candidates(n: usize) -> u32 {
    u32::try_from(n).expect("at most 64 candidate values")
}

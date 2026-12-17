//! Path functions checked against a reference search on random graphs.
//!
//! On small random directed graphs (with self-loops and parallel edges), the
//! shortest `length(p)` of a variable-length `MATCH` must equal the BFS
//! distance that `heuristic-search` finds, and every matched path must be
//! consistent: `length(p)`, `relationships(p)` and `nodes(p)` agree, and the
//! `startNode` / `endNode` of each relationship chain the path's nodes along
//! edges of the graph.

use std::collections::BTreeMap;

use heuristic_search::{Limits, Successors, bfs};
use petgraph::Graph;
use petgraph_decypher::{EdgeData, NodeData, Parameters, PetgraphCypher, PetgraphCypherMut, Value};

/// The longest path the `MATCH` patterns look for.
const MAX_HOPS: usize = 6;

/// A directed graph as adjacency lists, the reference for the engine.
struct Adjacency(Vec<Vec<usize>>);

impl Successors for Adjacency {
    type State = usize;
    type Action = usize;
    type Cost = u32;

    fn successors(&self, state: &usize, mut emit: impl FnMut(usize, usize, u32)) {
        for &target in &self.0[*state] {
            emit(target, target, 1);
        }
    }
}

/// A xorshift64 generator: reproducible graphs without a dependency.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        usize::try_from(self.0 % u64::try_from(n).unwrap()).unwrap()
    }
}

/// A node index or a count as a Cypher integer.
fn count(n: usize) -> i64 {
    i64::try_from(n).expect("a test graph is small")
}

fn int(v: &Value) -> i64 {
    match v {
        Value::Integer(i) => *i,
        other => panic!("expected an integer, got {other:?}"),
    }
}

fn ints(v: &Value) -> Vec<i64> {
    match v {
        Value::List(items) => items.iter().map(int).collect(),
        other => panic!("expected a list, got {other:?}"),
    }
}

/// A petgraph graph with nodes `(:N {i})` for `0..nodes` and an `E`
/// relationship per edge.
fn build(nodes: usize, edges: &[(usize, usize)]) -> Graph<NodeData, EdgeData> {
    let mut graph = Graph::<NodeData, EdgeData>::new();
    let edge_list = Value::List(
        edges
            .iter()
            .map(|&(a, b)| Value::List(vec![Value::from(count(a)), Value::from(count(b))]))
            .collect(),
    );
    let params = Parameters::from([
        ("n".to_owned(), Value::from(count(nodes))),
        ("edges".to_owned(), edge_list),
    ]);
    graph
        .cypher_mut_params("UNWIND range(0, $n - 1) AS i CREATE (:N {i: i})", &params)
        .unwrap();
    graph
        .cypher_mut_params(
            "UNWIND $edges AS e MATCH (a:N {i: e[0]}), (b:N {i: e[1]}) CREATE (a)-[:E]->(b)",
            &params,
        )
        .unwrap();
    graph
}

#[test]
fn shortest_variable_length_match_equals_bfs_distance() {
    let mut rng = Rng(0x5eed_cafe_f00d_d00d);
    let mut reachable = 0;
    for _ in 0..50 {
        let nodes = 2 + rng.below(7);
        let edges: Vec<(usize, usize)> = (0..rng.below(nodes * 3))
            .map(|_| (rng.below(nodes), rng.below(nodes)))
            .collect();
        let mut adjacency = vec![Vec::new(); nodes];
        for &(a, b) in &edges {
            adjacency[a].push(b);
        }
        let reference = Adjacency(adjacency);
        let graph = build(nodes, &edges);

        for s in 0..nodes {
            for t in (0..nodes).filter(|&t| t != s) {
                let expected = bfs(&reference, s, &|x: &usize| *x == t, Limits::NONE)
                    .solution()
                    .map(heuristic_search::Solution::len)
                    .filter(|&d| d <= MAX_HOPS);
                let params = Parameters::from([
                    ("s".to_owned(), Value::from(count(s))),
                    ("t".to_owned(), Value::from(count(t))),
                ]);
                let result = graph
                    .cypher_params(
                        &format!(
                            "MATCH p = (:N {{i: $s}})-[*1..{MAX_HOPS}]->(:N {{i: $t}}) \
                             RETURN min(length(p)) AS d"
                        ),
                        &params,
                    )
                    .unwrap();
                let got = match result.column("d").next() {
                    Some(Value::Null) | None => None,
                    Some(v) => Some(usize::try_from(int(v)).unwrap()),
                };
                assert_eq!(got, expected, "{s} -> {t} in {edges:?}");
                reachable += usize::from(got.is_some());
            }
        }
    }
    assert!(
        reachable > 100,
        "too few reachable pairs ({reachable}) to test"
    );
}

#[test]
fn path_functions_agree_on_every_matched_path() {
    let mut rng = Rng(0x0dd_ba11);
    let mut paths = 0;
    for _ in 0..50 {
        let nodes = 2 + rng.below(6);
        let edges: Vec<(usize, usize)> = (0..rng.below(nodes * 2 + 1))
            .map(|_| (rng.below(nodes), rng.below(nodes)))
            .collect();
        // How many relationships join each ordered pair of nodes.
        let mut multiplicity: BTreeMap<(i64, i64), usize> = BTreeMap::new();
        for &(a, b) in &edges {
            *multiplicity.entry((count(a), count(b))).or_default() += 1;
        }
        let graph = build(nodes, &edges);
        let result = graph
            .cypher(
                "MATCH p = (a:N)-[*1..4]->(b) \
                 RETURN a.i AS s, length(p) AS l, size(relationships(p)) AS r, \
                 [x IN nodes(p) | x.i] AS ns, \
                 [x IN relationships(p) | [startNode(x).i, endNode(x).i]] AS rs, \
                 head(nodes(p)) = a AS first, last(nodes(p)) = b AS final",
            )
            .unwrap();
        for row in result.rows() {
            paths += 1;
            let (l, r) = (int(row.get("l").unwrap()), int(row.get("r").unwrap()));
            let ns = ints(row.get("ns").unwrap());
            assert_eq!(l, r, "length(p) and relationships(p) in {edges:?}");
            assert_eq!(count(ns.len()), l + 1, "nodes(p) in {edges:?}");
            assert_eq!(ns[0], int(row.get("s").unwrap()));
            assert_eq!(row.get("first"), Some(&Value::from(true)));
            assert_eq!(row.get("final"), Some(&Value::from(true)));
            let Some(Value::List(rs)) = row.get("rs") else {
                panic!("rs is not a list");
            };
            let mut used: BTreeMap<(i64, i64), usize> = BTreeMap::new();
            for (k, pair) in rs.iter().enumerate() {
                let pair = ints(pair);
                let hop = (pair[0], pair[1]);
                assert_eq!(hop, (ns[k], ns[k + 1]), "hop {k} in {edges:?}");
                // A path uses each relationship at most once.
                let n = used.entry(hop).or_default();
                *n += 1;
                assert!(
                    *n <= multiplicity.get(&hop).copied().unwrap_or(0),
                    "hop {hop:?} used more often than it exists in {edges:?}"
                );
            }
        }
    }
    assert!(paths > 100, "too few paths ({paths}) to test");
}

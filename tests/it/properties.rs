//! Property tests: the export round-trips random graphs, and `Value::order`
//! is a total order that agrees with equality.

use std::cmp::Ordering;

use petgraph::Graph;
use petgraph::graph::{EdgeIndex, NodeIndex};
use petgraph_decypher::{
    EdgeData, NodeData, Properties, Value, build_graph_from_cypher, to_cypher_create,
};
use proptest::prelude::*;

/// A label, relationship type or property key: any short string, so the
/// export must quote spaces, backticks, keywords and the empty name.
fn name() -> impl Strategy<Value = String> {
    prop::string::string_regex("(?s).{0,8}").expect("valid regex")
}

/// A value `CREATE` can store: a scalar, or a list of scalars of one kind.
fn property_value() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        any::<String>().prop_map(Value::from),
        prop::collection::vec(any::<bool>(), 0..4).prop_map(Value::from),
        prop::collection::vec(any::<i64>(), 0..4).prop_map(Value::from),
        prop::collection::vec(any::<String>(), 0..4).prop_map(Value::from),
    ]
}

/// A property map of up to three entries.
fn properties() -> impl Strategy<Value = Properties> {
    prop::collection::btree_map(name(), property_value(), 0..3)
}

/// A graph of one to five nodes with up to six relationships between them.
fn graph() -> impl Strategy<Value = Graph<NodeData, EdgeData>> {
    let node = (prop::collection::btree_set(name(), 0..3), properties());
    let edge = (
        any::<prop::sample::Index>(),
        any::<prop::sample::Index>(),
        name(),
        properties(),
    );
    (
        prop::collection::vec(node, 1..6),
        prop::collection::vec(edge, 0..7),
    )
        .prop_map(|(nodes, edges)| {
            let mut graph = Graph::new();
            let count = nodes.len();
            for (labels, properties) in nodes {
                graph.add_node(NodeData {
                    variable: None,
                    labels: labels.into_iter().collect(),
                    properties,
                });
            }

            for (source, target, rel_type, properties) in edges {
                graph.add_edge(
                    NodeIndex::new(source.index(count)),
                    NodeIndex::new(target.index(count)),
                    EdgeData {
                        variable: None,
                        rel_type,
                        properties,
                    },
                );
            }

            graph
        })
}

/// Whether two values are the same: equivalent and of the same type, so
/// `1` and `1.0` differ but two `NaN`s do not.
fn same_value(a: &Value, b: &Value) -> bool {
    a.type_name() == b.type_name() && a.equivalent(b)
}

/// Whether two property maps have the same keys with the same values.
fn same_properties(a: &Properties, b: &Properties) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|((ka, va), (kb, vb))| ka == kb && same_value(va, vb))
}

/// A value of any kind, nested up to three levels.
fn value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::from),
        any::<i64>().prop_map(Value::from),
        any::<f64>().prop_map(Value::from),
        // Numbers close to each other and to 2^53, where integers and floats
        // stop converting exactly.
        (-3_i64..3).prop_map(|i| Value::from((1_i64 << 53) + i)),
        (-3_i64..3).prop_map(|i| Value::from(rounded((1_i64 << 53) + i))),
        "[a-c]{0,2}".prop_map(Value::from),
        (0_usize..3).prop_map(|i| Value::Node(NodeIndex::new(i))),
        (0_usize..3).prop_map(|i| Value::Relationship(EdgeIndex::new(i))),
    ];
    leaf.prop_recursive(3, 16, 3, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..3).prop_map(Value::List),
            prop::collection::btree_map("[a-c]", inner, 0..3).prop_map(Value::Map),
        ]
    })
}

proptest! {
    /// Reading the exported script back gives the same nodes and
    /// relationships, in the same order.
    #[test]
    fn export_round_trips(graph in graph()) {
        let script = to_cypher_create(&graph).unwrap();
        let copy = build_graph_from_cypher(&script).unwrap();

        prop_assert_eq!(copy.node_count(), graph.node_count(), "{}", script);
        prop_assert_eq!(copy.edge_count(), graph.edge_count(), "{}", script);
        for n in graph.node_indices() {
            prop_assert_eq!(&copy[n].labels, &graph[n].labels, "{}", script);
            prop_assert!(same_properties(&copy[n].properties, &graph[n].properties), "{}", script);
        }

        for e in graph.edge_indices() {
            prop_assert_eq!(copy.edge_endpoints(e), graph.edge_endpoints(e), "{}", script);
            prop_assert_eq!(&copy[e].rel_type, &graph[e].rel_type, "{}", script);
            prop_assert!(same_properties(&copy[e].properties, &graph[e].properties), "{}", script);
        }
    }

    /// Swapping the operands reverses the order.
    #[test]
    fn order_is_antisymmetric(a in value(), b in value()) {
        prop_assert_eq!(a.order(&b), b.order(&a).reverse());
    }

    /// Sorted values stay sorted pairwise, so the order is transitive.
    #[test]
    fn order_is_transitive(a in value(), b in value(), c in value()) {
        let mut values = [a, b, c];
        values.sort_by(Value::order);

        prop_assert_ne!(values[0].order(&values[1]), Ordering::Greater);
        prop_assert_ne!(values[1].order(&values[2]), Ordering::Greater);
        prop_assert_ne!(values[0].order(&values[2]), Ordering::Greater);
    }

    /// Values that `=` calls equal are equivalent for grouping and `DISTINCT`.
    #[test]
    fn equality_implies_equivalence(a in value(), b in value()) {
        if a.cypher_eq(&b) == Some(true) {
            prop_assert!(a.equivalent(&b));
        }
    }
}

/// `i` rounded to the nearest float: near 2^53 the conversion is inexact on
/// purpose, to test integer and float comparisons there.
#[expect(
    clippy::cast_precision_loss,
    reason = "the test wants the rounding of integers near 2^53"
)]
fn rounded(i: i64) -> f64 {
    i as f64
}

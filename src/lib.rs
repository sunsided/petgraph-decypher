//! `petgraph-decypher` – run openCypher queries against [`petgraph`] graphs.
//!
//! Queries are parsed and analyzed by [`decypher`] and executed directly on
//! its high-level IR. Read queries work on any `Graph<N, E>` or
//! `StableGraph<N, E>` whose weights implement [`CypherNode`] /
//! [`CypherEdge`]; mutating queries also need [`CypherNodeMut`] /
//! [`CypherEdgeMut`]. [`NodeData`] and [`EdgeData`] implement all four.
//!
//! # Example
//!
//! ```rust
//! use petgraph_decypher::{PetgraphCypher, PetgraphCypherMut, Value, build_graph_from_cypher};
//!
//! let mut graph = build_graph_from_cypher(
//!     "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
//! )?;
//! graph.cypher_mut("MATCH (p:Person {name: 'Bob'}) SET p.age = 42")?;
//!
//! let result = graph.cypher("MATCH (a)-[:KNOWS]->(b) RETURN a.name, b.age")?;
//! assert_eq!(result.columns(), ["a.name", "b.age"]);
//! let row = result.rows().next().unwrap();
//! assert_eq!(row.get("a.name"), Some(&Value::from("Alice")));
//! assert_eq!(row.get("b.age"), Some(&Value::from(42)));
//! # Ok::<(), petgraph_decypher::CypherError>(())
//! ```
//!
//! Use [`Query`] to parse a query once and run it many times.
//!
//! # How a query runs
//!
//! ```mermaid
//! flowchart LR
//!     text[query text] -->|decypher: parse, analyze| hir[HIR]
//!     hir -->|Query::new: resolve names and functions| query[Query]
//!     query -->|execute / execute_mut| ops[operations over rows]
//!     ops -->|success: apply deletions| result[QueryResult]
//!     ops -->|error: undo every change| err[CypherError]
//! ```
//!
//! Each clause maps the current rows to new ones. Updates change the graph
//! at once and log how to undo them; deletions wait until the query has
//! finished, so indices stay valid while it runs.
//!
//! # Graph types and deletion
//!
//! `DELETE` takes effect when the query finishes. On a [`petgraph::Graph`],
//! removing an element moves the last element into its slot, so indices of
//! *other* elements may change, including node and relationship values in
//! the result of the deleting query itself. Use a
//! [`petgraph::stable_graph::StableGraph`] when indices must stay valid.
//!
//! A query that fails leaves the graph unchanged.
//!
//! # Selections and petgraph algorithms
//!
//! [`PetgraphCypher::cypher_select`] turns the nodes, relationships and paths
//! a query returns into a [`Selection`]. Its views ([`Selection::induced`],
//! [`Selection::edge_filtered`]) keep the original indices, so petgraph
//! algorithms run on the selected slice and report results for the original
//! graph; [`Selection::subgraph`] copies the slice into a graph of its own.

#![forbid(unsafe_code)]

mod element;
pub mod error;
mod exec;
mod export;
mod graph;
mod prepared;
mod result;
mod selection;
mod value;

pub use element::{CypherEdge, CypherEdgeMut, CypherNode, CypherNodeMut, EdgeData, NodeData};
pub use error::CypherError;
pub use exec::Parameters;
pub use export::to_cypher_create;
pub use graph::{CypherGraph, CypherGraphMut};
pub use prepared::Query;
pub use result::{QueryResult, Row};
pub use selection::{Selection, Subgraph};
pub use value::{Path, Properties, Value};

/// Doctests for the code examples in README.md (not part of the API).
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
mod readme_doctests {}

use petgraph::Graph;

/// Runs read-only Cypher queries on a graph.
pub trait PetgraphCypher: CypherGraph + Sized {
    /// Runs a read-only query.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Query::new`] and [`Query::execute`].
    fn cypher(&self, query: &str) -> Result<QueryResult, CypherError> {
        Query::new(query)?.execute(self, &Parameters::new())
    }

    /// Runs a read-only query with parameters (`$name` reads `params["name"]`).
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Query::new`] and [`Query::execute`].
    fn cypher_params(&self, query: &str, params: &Parameters) -> Result<QueryResult, CypherError> {
        Query::new(query)?.execute(self, params)
    }

    /// Runs a read-only query and selects the nodes, relationships and paths
    /// it returns. For parameters, run a [`Query`] and use
    /// [`Selection::from_result`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Query::new`] and [`Query::execute`].
    fn cypher_select(&self, query: &str) -> Result<Selection, CypherError> {
        let result = self.cypher(query)?;
        Ok(Selection::from_result(&result, self))
    }
}

impl<G: CypherGraph> PetgraphCypher for G {}

/// Runs any Cypher query, including `CREATE`, `MERGE`, `SET`, `REMOVE` and
/// `DELETE`, on a graph.
pub trait PetgraphCypherMut: CypherGraphMut + Sized {
    /// Runs a query that may modify the graph and returns its rows.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Query::new`] and [`Query::execute_mut`].
    fn cypher_mut(&mut self, query: &str) -> Result<QueryResult, CypherError> {
        Query::new(query)?.execute_mut(self, &Parameters::new())
    }

    /// Runs a query that may modify the graph, with parameters.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Query::new`] and [`Query::execute_mut`].
    fn cypher_mut_params(
        &mut self,
        query: &str,
        params: &Parameters,
    ) -> Result<QueryResult, CypherError> {
        Query::new(query)?.execute_mut(self, params)
    }
}

impl<G: CypherGraphMut> PetgraphCypherMut for G {}

/// Builds a new graph with custom weights by running `query` (typically
/// `CREATE` / `MERGE` clauses) on an empty graph.
///
/// # Errors
///
/// Returns the errors of [`Query::new`] and [`Query::execute_mut`].
///
/// ```rust
/// use petgraph_decypher::{EdgeData, NodeData, build_graph_from_cypher_typed};
///
/// let graph = build_graph_from_cypher_typed::<NodeData, EdgeData>(
///     "CREATE (:Person {name: 'Alice'})-[:KNOWS]->(:Person {name: 'Bob'})",
/// )?;
/// assert_eq!((graph.node_count(), graph.edge_count()), (2, 1));
/// # Ok::<(), petgraph_decypher::CypherError>(())
/// ```
pub fn build_graph_from_cypher_typed<N: CypherNodeMut, E: CypherEdgeMut>(
    query: &str,
) -> Result<Graph<N, E>, CypherError> {
    let mut graph = Graph::new();
    graph.cypher_mut(query)?;
    Ok(graph)
}

/// Builds a new `Graph<NodeData, EdgeData>` by running `query` on an empty
/// graph.
///
/// # Errors
///
/// Returns the errors of [`Query::new`] and [`Query::execute_mut`].
///
/// ```rust
/// use petgraph_decypher::build_graph_from_cypher;
///
/// let graph = build_graph_from_cypher(
///     "CREATE (a:Person {name: 'Alice'})-[:KNOWS]->(b:Person {name: 'Bob'})",
/// )?;
/// let edge = graph.edge_indices().next().unwrap();
/// assert_eq!(graph[edge].rel_type, "KNOWS");
/// # Ok::<(), petgraph_decypher::CypherError>(())
/// ```
pub fn build_graph_from_cypher(query: &str) -> Result<Graph<NodeData, EdgeData>, CypherError> {
    build_graph_from_cypher_typed(query)
}

//! Integration tests of the public API, in one test binary.
//!
//! The openCypher TCK and the Neo4j conformance gates are separate binaries
//! (`tests/tck.rs`, `tests/conformance.rs`): they use their own test harness.

mod builder;
mod export;
mod expressions;
mod functions;
mod parser;
mod path_oracle;
mod properties;
mod query;
mod selection;
mod subqueries;

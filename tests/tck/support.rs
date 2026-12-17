//! Shared support for the TCK and conformance gates: a Gherkin reader, the
//! TCK value model, and a runner that executes scenarios on petgraph.
//!
//! The gate binaries load this file with `#[path]`, so its children name
//! their files explicitly: a `#[path]` module resolves children like `mod.rs`.

#[path = "support/engine.rs"]
pub mod engine;
#[path = "support/gherkin.rs"]
pub mod gherkin;
#[path = "support/runner.rs"]
pub mod runner;
#[path = "support/suite.rs"]
pub mod suite;
#[path = "support/value.rs"]
pub mod value;

//! Execution conformance gate against the openCypher 2024.3 TCK.
//!
//! Every scenario in `tests/tck/features` is executed against a petgraph
//! graph: setup queries run through the mutation API, the query under test
//! runs, and its result table, expected error and side effects are compared
//! with the scenario (see `tests/tck/README.md`).
//!
//! Known failures are listed in `tests/tck/known_failures.txt`. The test fails
//! on any failure not in the list and on any listed scenario that now passes,
//! so the list can only shrink. Regenerate it with
//! `TCK_BLESS=1 cargo test --test tck`.
//!
//! Environment variables:
//! - `TCK_FILTER=<text>`: run only scenarios whose id or name contains `text`
//!   (the gate is then not enforced);
//! - `TCK_VERBOSE=1`: print every failing scenario with its reason.

#[path = "tck/support/mod.rs"]
mod support;

use std::path::PathBuf;
use std::process::ExitCode;

use support::suite::{Suite, run_suite};

fn main() -> ExitCode {
    run_suite(&Suite {
        dir: PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/tck"),
        title: "openCypher TCK",
        env_prefix: "TCK",
        test_name: "tck",
        float_digits: 0,
        ids_by_name: false,
    })
}

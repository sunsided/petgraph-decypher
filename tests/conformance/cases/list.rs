//! List functions.

use super::pool::{LISTS, MAPS, NULL, STRINGS};
use super::{Case, calls, expr, values};

pub fn cases() -> Vec<Case> {
    let lists: &[&str] = &values(&[&[NULL], LISTS, &["1"]]);
    let mut out = Vec::new();
    for f in ["head", "last", "tail", "reverse"] {
        out.extend(calls(f, &[lists]));
    }
    out.extend(calls(
        "size",
        &[&values(&[&[NULL], LISTS, STRINGS, &["1"]])],
    ));
    out.extend(calls(
        "isEmpty",
        &[&values(&[&[NULL], LISTS, MAPS, &["''", "'a'", "1"]])],
    ));
    out.push(expr("size", "size([x IN range(1, 10) WHERE x % 2 = 0])"));
    let bound: &[&str] = &[NULL, "0", "1", "-2", "5"];
    out.extend(calls("range", &[bound, bound]));
    out.extend(calls(
        "range",
        &[
            &["0", "5", "-1"],
            &["5", "0", "-1"],
            &[NULL, "1", "2", "-1", "-2", "0"],
        ],
    ));
    out.extend(calls("range", &[&["1.5", "'a'"], &["3"]]));
    out
}

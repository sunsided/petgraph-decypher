//! Null handling, type inspection and non-deterministic functions.

use super::pool::{BOOLS, FLOATS, LISTS, MAPS, NAN, NODE, NULL, PATH, REL, STRINGS};
use super::{Case, calls, expr, values};

pub fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let any: &[&str] = &values(&[
        &[NULL, "1"],
        FLOATS,
        &[NAN],
        STRINGS,
        BOOLS,
        LISTS,
        MAPS,
        &[NODE, REL, PATH, "[n]", "[1, 'a']"],
    ]);
    out.extend(calls("valueType", &[any]));
    let small: &[&str] = &[NULL, "1", "'a'", "[]"];
    out.extend(calls("coalesce", &[small]));
    out.extend(calls("coalesce", &[small, small]));
    out.extend(calls("coalesce", &[&[NULL], &[NULL]]));
    out.extend(calls("coalesce", &[&[NULL], &["null"], &["2"]]));
    out.extend(calls("nullIf", &[small, &[NULL, "1", "1.0", "'a'", "[]"]]));
    // Not deterministic: only their shape.
    out.push(expr("randomUUID", "valueType(randomUUID())"));
    out.push(expr("randomUUID", "size(randomUUID())"));
    out.push(expr("randomUUID", "randomUUID() <> randomUUID()"));
    out.push(expr("randomUUID", "substring(randomUUID(), 14, 1)"));
    out.push(expr("timestamp", "valueType(timestamp())"));
    out.push(expr("timestamp", "timestamp() > 1700000000000"));
    out.push(expr("timestamp", "timestamp() = timestamp()"));
    out
}

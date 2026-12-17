//! Type conversion functions.

use super::pool::{BOOLS, FLOATS, LISTS, MAPS, NAN, NODE, NULL, STRINGS};
use super::{Case, calls, values};

pub fn cases() -> Vec<Case> {
    let any: &[&str] = &values(&[
        &[NULL, "0", "1", "42", "-1"],
        FLOATS,
        &[
            NAN,
            "' 42 '",
            "'1e3'",
            "'1e30'",
            "'Infinity'",
            "'inf'",
            "'nan'",
            "'FALSE'",
            "'x'",
        ],
        STRINGS,
        BOOLS,
        &LISTS[..2],
        MAPS,
        &[NODE],
    ]);
    let mut out = Vec::new();
    for f in [
        "toBoolean",
        "toInteger",
        "toFloat",
        "toString",
        "toBooleanOrNull",
        "toIntegerOrNull",
        "toFloatOrNull",
        "toStringOrNull",
    ] {
        out.extend(calls(f, &[any]));
    }
    let lists: &[&str] = &[
        NULL,
        "[]",
        "['1', 2.7, 'x', null, true]",
        "['true', 0, 'no', false]",
        "[1, 'a', {k: 1}, [2]]",
        "1",
    ];
    for f in [
        "toBooleanList",
        "toIntegerList",
        "toFloatList",
        "toStringList",
    ] {
        out.extend(calls(f, &[lists]));
    }
    out
}

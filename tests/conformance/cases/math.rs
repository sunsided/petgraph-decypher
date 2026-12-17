//! Numeric functions.

use super::pool::{FLOATS, INTS, NAN, NULL};
use super::{Case, calls, expr, values};

pub fn cases() -> Vec<Case> {
    let num: &[&str] = &values(&[&[NULL], INTS, FLOATS, &[NAN, "'x'"]]);
    let mut out = Vec::new();
    for f in [
        "abs", "ceil", "floor", "sign", "sqrt", "exp", "log", "log10", "sin", "cos", "tan", "cot",
        "asin", "acos", "atan", "degrees", "radians", "haversin", "isNaN",
    ] {
        out.extend(calls(f, &[num]));
    }
    out.extend(calls("e", &[]));
    out.extend(calls("pi", &[]));
    let small: &[&str] = &[NULL, "0", "1", "-1", "0.5", "'x'"];
    out.extend(calls("atan2", &[small, small]));
    let x: &[&str] = &[NULL, "2.5", "-2.5", "1.25", "-1.35", "3", "'x'"];
    out.extend(calls("round", &[x]));
    out.extend(calls("round", &[x, &[NULL, "0", "1", "-1", "2.5"]]));
    out.extend(calls(
        "round",
        &[
            &["2.5", "-2.5", "1.25", "1.35", "3"],
            &["0", "1"],
            &[
                NULL,
                "'UP'",
                "'DOWN'",
                "'CEILING'",
                "'FLOOR'",
                "'HALF_UP'",
                "'HALF_DOWN'",
                "'HALF_EVEN'",
                "'NOPE'",
            ],
        ],
    ));
    // Not deterministic: only its type and range.
    out.push(expr("rand", "valueType(rand())"));
    out.push(expr("rand", "rand() >= 0.0 AND rand() < 1.0"));
    out
}

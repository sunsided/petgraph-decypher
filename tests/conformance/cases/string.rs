//! String functions.

use super::pool::{NULL, STRINGS};
use super::{Case, calls, values};

pub fn cases() -> Vec<Case> {
    let s: &[&str] = &values(&[&[NULL], STRINGS, &["42"]]);
    let mut out = Vec::new();
    for f in [
        "toUpper",
        "toLower",
        "upper",
        "lower",
        "trim",
        "lTrim",
        "rTrim",
        "btrim",
        "char_length",
        "character_length",
    ] {
        out.extend(calls(f, &[s]));
    }
    let padded: &[&str] = &[NULL, "'xxhixx'", "'  hi  '", "''"];
    let chars: &[&str] = &[NULL, "'x'", "''", "'xy'"];
    for f in ["lTrim", "rTrim", "btrim"] {
        out.extend(calls(f, &[padded, chars]));
    }
    let text: &[&str] = &[NULL, "'hello'", "''", "1"];
    let index: &[&str] = &[NULL, "0", "1", "3", "10", "-1"];
    out.extend(calls("substring", &[text, index]));
    out.extend(calls(
        "substring",
        &[
            &["'hello'", "''"],
            &["0", "1", "10"],
            &[NULL, "0", "2", "10", "-1"],
        ],
    ));
    out.extend(calls("left", &[text, index]));
    out.extend(calls("right", &[text, index]));
    out.extend(calls(
        "replace",
        &[
            &[NULL, "'hello'", "''"],
            &[NULL, "'l'", "''", "'hello'"],
            &[NULL, "'L'", "''"],
        ],
    ));
    out.extend(calls(
        "split",
        &[
            &[NULL, "'a,b,,c'", "''", "'abc'"],
            &[NULL, "','", "''", "[',', 'b']", "[]"],
        ],
    ));
    out.extend(calls("reverse", &[&[NULL, "'abc'", "''", "'é😀'"]]));
    out
}

//! Functions and operators of Cypher 25, recorded from Neo4j 2026.10.

use super::pool::{FLOATS, INTS, LISTS, NAN, NULL, STRINGS};
use super::{Case, calls, expr, values};

pub fn cases() -> Vec<Case> {
    let mut out = Vec::new();
    let num: &[&str] = &values(&[&[NULL], INTS, FLOATS, &[NAN, "1000", "'x'"]]);
    for f in ["cosh", "sinh", "tanh", "coth"] {
        out.extend(calls(f, &[num]));
    }

    let text: &[&str] = &values(&[
        &[NULL],
        STRINGS,
        &["'\\u0041\\u030A'", "'\\u00C5'", "'\u{fb01}'", "1"],
    ]);
    out.extend(calls("normalize", &[text]));
    out.extend(calls("normalize", &[text, &["NFC", "NFD", "NFKC", "NFKD"]]));

    let vectors: &[&str] = &[
        NULL,
        "[1.0, 0.0]",
        "[0.0, 1.0]",
        "[1, 2]",
        "[2, 4]",
        "[0, 0]",
        "[1, null]",
        "[1.7, -2.3, 9.1]",
        "[4.4, 0.5, -3.3]",
        "[]",
        "1",
    ];
    for f in ["vector.similarity.cosine", "vector.similarity.euclidean"] {
        out.extend(calls(f, &[vectors, vectors]));
    }

    out.extend(operators());
    out
}

/// `||`, `=~`, `IS ::`, `IS NORMALIZED`, `allReduce`, interpolated
/// strings and map comprehensions, each on typical and edge-case operands.
fn operators() -> Vec<Case> {
    let mut out = string_operators();
    out.extend(type_predicates());
    out.extend(scoped_expressions());
    out
}

/// `||` and `=~`.
fn string_operators() -> Vec<Case> {
    let mut out = Vec::new();
    let operands: &[&str] = &values(&[&[NULL, "'a'", "''", "1"], LISTS]);
    for a in operands {
        for b in operands {
            out.push(expr("||", &format!("{a} || {b}")));
        }
    }

    let patterns: &[&str] = &[NULL, "'a.*'", "'b'", "'(?i)ABC'", "'a.b'", "''", "'('", "1"];
    for text in [NULL, "'abc'", "'a\\nb'", "''", "1"] {
        for pattern in patterns {
            out.push(expr("=~", &format!("{text} =~ {pattern}")));
        }
    }

    out
}

/// `IS ::` and `IS NORMALIZED`.
fn type_predicates() -> Vec<Case> {
    let mut out = Vec::new();

    let types = [
        "INTEGER",
        "INTEGER NOT NULL",
        "STRING | INTEGER",
        "ANY<BOOLEAN | FLOAT>",
        "LIST<INTEGER>",
        "LIST<INTEGER NOT NULL>",
        "LIST<NOTHING>",
        "LIST<NULL>",
        "PROPERTY VALUE",
        "MAP",
        "NODE",
        "RELATIONSHIP",
        "PATH",
        "NOTHING",
        "NULL",
        "ANY",
    ];
    let values: &[&str] = &[
        NULL,
        "1",
        "1.5",
        "'a'",
        "[]",
        "[1, null]",
        "[1, 'a']",
        "{a: 1}",
        "n",
        "r",
        "p",
    ];
    for t in types {
        for v in values {
            out.push(expr("IS ::", &format!("{v} IS :: {t}")));
        }
        out.push(expr("IS NOT ::", &format!("null IS NOT :: {t}")));
    }

    for v in [NULL, "'\\u0041\\u030A'", "'\\u00C5'", "'\u{fb01}'", "1"] {
        for form in ["", "NFD ", "NFKC ", "NOT NFKD "] {
            out.push(expr("IS NORMALIZED", &format!("{v} IS {form}NORMALIZED")));
        }
    }

    out
}

/// `allReduce`, interpolated strings and map comprehensions.
fn scoped_expressions() -> Vec<Case> {
    let mut out = Vec::new();

    for list in [NULL, "[]", "[1, 2, 3]", "[1, null]"] {
        for predicate in [
            "acc < 10",
            "acc < 3",
            "acc IS NULL",
            "CASE WHEN acc = 1 THEN null ELSE true END",
        ] {
            out.push(expr(
                "allReduce",
                &format!("allReduce(acc = 0, x IN {list} | acc + x, {predicate})"),
            ));
        }
    }

    for part in [
        NULL, "'x'", "1", "1.5", "true", "1e20", "[1]", "{a: 1}", "n",
    ] {
        out.push(expr("interpolation", &format!("s'<{{{part}}}>'")));
    }

    for (source, body) in [
        ("x IN [1, 2]", "toString(x): x * 2"),
        ("x IN [1, 2, 3] WHERE x > 1", "toString(x): x"),
        ("x IN [1, 2]", "'k': x"),
        ("x IN null", "'k': x"),
        ("x IN [1]", "'a': null"),
        ("x IN [1]", "null: x"),
        ("k: v IN {a: 1, b: 2}", "k + 'x': v"),
    ] {
        out.push(expr("map comprehension", &format!("{{{source} | {body}}}")));
    }

    out
}

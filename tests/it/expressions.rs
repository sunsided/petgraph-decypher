//! Cypher 25 operators and expressions, with the results Neo4j 2026.10
//! gives for the same queries.

use petgraph::Graph;
use petgraph_decypher::{CypherError, EdgeData, NodeData, Parameters, PetgraphCypher, Value};

/// The single value `RETURN <expr>` produces, with `params`.
fn value_with(expr: &str, params: &Parameters) -> Result<Value, CypherError> {
    let g = Graph::<NodeData, EdgeData>::new();
    let result = g.cypher_params(&format!("RETURN {expr} AS v"), params)?;
    Ok(result.column("v").next().cloned().unwrap_or_default())
}

/// The single value `RETURN <expr>` produces.
///
/// # Panics
///
/// Panics if the query fails.
fn ok(expr: &str) -> Value {
    value_with(expr, &Parameters::new()).unwrap_or_else(|e| panic!("{expr}: {e}"))
}

/// Parameters with the single value `$p`.
fn param(value: Value) -> Parameters {
    Parameters::from([("p".to_owned(), value)])
}

/// Whether `RETURN <expr>` fails with a type mismatch when `$p` is `value`.
fn type_error_for(expr: &str, value: Value) -> bool {
    matches!(
        value_with(expr, &param(value)),
        Err(CypherError::TypeMismatch(_))
    )
}

/// The map value with `entries`.
fn map<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v))
            .collect(),
    )
}

/// `||` concatenates two strings or two lists, and nothing else.
#[test]
fn concatenation() {
    assert_eq!(ok("'a' || 'b'"), Value::from("ab"));
    assert_eq!(ok("[1] || [2]"), Value::from(vec![1, 2]));
    assert_eq!(ok("'a' || null"), Value::Null);
    assert_eq!(ok("null || [1]"), Value::Null);
    assert!(type_error_for("$p || 'a'", Value::from(1)));
    assert!(type_error_for("$p || null", Value::from(1)));
    assert!(type_error_for("null || $p", Value::from(1)));
    assert!(type_error_for("[1] || $p", Value::from("a")));
    assert!(type_error_for("'a' || $p", Value::from(vec![1])));
}

/// `=~` matches the whole string. Like `STARTS WITH`, a value that is not
/// a string gives `null`, as in Neo4j at runtime.
#[test]
fn regular_expressions() {
    assert_eq!(ok("'abc' =~ 'a.*'"), Value::from(true));
    assert_eq!(ok("'abc' =~ 'b'"), Value::from(false));
    assert_eq!(ok("'ABC' =~ '(?i)abc'"), Value::from(true));
    assert_eq!(ok("'a\\nb' =~ 'a.b'"), Value::from(false));
    assert_eq!(ok("'abc' =~ null"), Value::Null);
    assert_eq!(
        value_with("$p =~ 'a'", &param(Value::from(1))).unwrap(),
        Value::Null
    );
    assert!(matches!(
        value_with("'a' =~ $p", &param(Value::from("("))),
        Err(CypherError::InvalidQuery(_))
    ));
}

/// `IS :: type` checks the type of a value; `null` is of every nullable
/// type.
#[test]
fn type_predicates() {
    assert_eq!(ok("1 IS :: INTEGER"), Value::from(true));
    assert_eq!(ok("null IS :: INTEGER"), Value::from(true));
    assert_eq!(ok("null IS :: INTEGER NOT NULL"), Value::from(false));
    assert_eq!(ok("null IS NOT :: INTEGER"), Value::from(false));
    assert_eq!(ok("1 IS NOT :: STRING"), Value::from(true));
    assert_eq!(ok("[1, null] IS :: LIST<INTEGER>"), Value::from(true));
    assert_eq!(
        ok("[1, 'a'] IS :: LIST<INTEGER | STRING>"),
        Value::from(true)
    );
    assert_eq!(ok("[[1]] IS :: PROPERTY VALUE"), Value::from(false));
}

/// `normalize` and `IS NORMALIZED` use the Unicode normal forms.
#[test]
fn normalization() {
    assert_eq!(
        ok("normalize('\\u0041\\u030A') = '\\u00C5'"),
        Value::from(true)
    );
    assert_eq!(
        ok("normalize('\\u00C5', NFD) = '\\u0041\\u030A'"),
        Value::from(true)
    );
    assert_eq!(ok("normalize('\u{fb01}', NFKC)"), Value::from("fi"));
    assert_eq!(ok("normalize(null)"), Value::Null);
    assert_eq!(ok("'\\u0041\\u030A' IS NORMALIZED"), Value::from(false));
    assert_eq!(ok("'\\u0041\\u030A' IS NFD NORMALIZED"), Value::from(true));
    assert_eq!(ok("'\u{fb01}' IS NOT NFKC NORMALIZED"), Value::from(true));
    assert_eq!(ok("null IS NORMALIZED"), Value::Null);
    assert_eq!(
        value_with("$p IS NORMALIZED", &param(Value::from(1))).unwrap(),
        Value::Null
    );
    assert!(type_error_for("normalize($p)", Value::from(1)));
}

/// Whether `RETURN <expr>` gives `expected` to 14 significant digits. The
/// math libraries of the JVM and of Rust can differ in the last bits.
fn close_to(expr: &str, expected: f64) -> bool {
    matches!(ok(expr), Value::Float(x) if ((x - expected) / expected).abs() < 1e-14)
}

/// The hyperbolic functions, with Neo4j's `NaN` for `coth(0)`.
#[test]
fn hyperbolic_functions() {
    assert!(close_to("cosh(1)", 1.543_080_634_815_244));
    assert!(close_to("sinh(1)", 1.175_201_193_643_801_4));
    assert!(close_to("tanh(1)", 0.761_594_155_955_764_9));
    assert!(close_to("coth(1)", 1.313_035_285_499_331_5));
    assert!(matches!(ok("coth(0)"), Value::Float(x) if x.is_nan()));
    assert!(matches!(ok("coth(1000)"), Value::Float(x) if x.is_nan()));
    assert_eq!(ok("cosh(null)"), Value::Null);
}

/// The vector similarity scores, rounded to 32-bit floats as Neo4j does.
#[test]
fn vector_similarity() {
    assert_eq!(
        ok("vector.similarity.cosine([1.0, 0.0], [0.0, 1.0])"),
        Value::from(0.5)
    );
    assert_eq!(
        ok("vector.similarity.cosine([1, 2], [2, 4])"),
        Value::from(1.0)
    );
    assert_eq!(
        ok("vector.similarity.euclidean([1.0, 0.0], [0.0, 1.0])"),
        Value::from(0.333_333_343_267_440_8)
    );
    assert_eq!(ok("vector.similarity.cosine(null, [1])"), Value::Null);
    assert!(matches!(
        value_with(
            "vector.similarity.cosine([0, 0], [1, 1])",
            &Parameters::new()
        ),
        Err(CypherError::RuntimeError(_))
    ));
}

/// `allReduce` tests its predicate after each step, not on the initial
/// value.
#[test]
fn all_reduce() {
    let all = |list: &str, predicate: &str| {
        ok(&format!(
            "allReduce(acc = 0, x IN {list} | acc + x, {predicate})"
        ))
    };
    assert_eq!(all("[1, 2, 3]", "acc < 10"), Value::from(true));
    assert_eq!(all("[1, 2, 3]", "acc < 3"), Value::from(false));
    assert_eq!(all("[]", "acc < 0"), Value::from(true));
    assert_eq!(all("null", "true"), Value::Null);
    let null_at_one = "CASE WHEN acc = 1 THEN null ELSE";
    assert_eq!(
        all("[1, 2]", &format!("{null_at_one} true END")),
        Value::Null
    );
    assert_eq!(
        all("[1, 2]", &format!("{null_at_one} acc < 2 END")),
        Value::from(false)
    );
}

/// `s'…{expr}…'` joins its parts as `toString` gives them.
#[test]
fn interpolated_strings() {
    assert_eq!(ok("s'Hi {'x'}!'"), Value::from("Hi x!"));
    assert_eq!(ok("s'{1}+{1.5}'"), Value::from("1+1.5"));
    assert_eq!(ok("s'{true}'"), Value::from("true"));
    assert_eq!(ok("s'a{null}b'"), Value::Null);
    assert_eq!(ok("s''"), Value::from(""));
    assert!(type_error_for("s'{$p}'", Value::from(vec![1])));
}

/// Map comprehensions over lists and maps; a later entry wins.
#[test]
fn map_comprehensions() {
    assert_eq!(
        ok("{x IN [1, 2] | toString(x): x * 2}"),
        map([("1", Value::from(2)), ("2", Value::from(4))])
    );
    assert_eq!(
        ok("{k: v IN {a: 1, b: 2} | k + 'x': v}"),
        map([("ax", Value::from(1)), ("bx", Value::from(2))])
    );
    assert_eq!(
        ok("{x IN [1, 2, 3] WHERE x > 1 | toString(x): x}"),
        map([("2", Value::from(2)), ("3", Value::from(3))])
    );
    assert_eq!(ok("{x IN [1, 2] | 'k': x}"), map([("k", Value::from(2))]));
    assert_eq!(ok("{x IN null | 'k': x}"), Value::Null);
    assert!(matches!(
        value_with("{x IN [1] | null: x}", &Parameters::new()),
        Err(CypherError::TypeMismatch(_))
    ));
}

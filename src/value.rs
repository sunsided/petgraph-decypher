//! Cypher values and their comparison semantics.

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::fmt;

use petgraph::graph::{EdgeIndex, NodeIndex};

/// A property map: property names to values.
pub type Properties = BTreeMap<String, Value>;

/// A Cypher value: a property value, a query parameter, or a cell of a query
/// result.
///
/// Graph elements are referenced by their petgraph index, so a result row
/// keeps node and relationship identity; look their data up in the graph
/// (`graph[node]`).
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Value {
    /// `null`.
    #[default]
    Null,
    /// `true` / `false`.
    Boolean(bool),
    /// A 64-bit signed integer.
    Integer(i64),
    /// A 64-bit float.
    Float(f64),
    /// A UTF-8 string.
    String(String),
    /// A list of values.
    List(Vec<Value>),
    /// A map with string keys.
    Map(BTreeMap<String, Value>),
    /// A node of the queried graph.
    Node(NodeIndex),
    /// A relationship (edge) of the queried graph.
    Relationship(EdgeIndex),
    /// A path through the queried graph.
    Path(Path),
}

/// A path: alternating nodes and relationships, starting and ending with a
/// node. `nodes.len() == relationships.len() + 1`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Path {
    /// The nodes along the path, in traversal order.
    pub nodes: Vec<NodeIndex>,
    /// The relationships along the path, in traversal order.
    pub relationships: Vec<EdgeIndex>,
}

impl Value {
    /// Whether the value is `null`.
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The Cypher type name, as used in error messages.
    #[must_use]
    pub fn type_name(&self) -> &'static str {
        match self {
            Value::Null => "NULL",
            Value::Boolean(_) => "BOOLEAN",
            Value::Integer(_) => "INTEGER",
            Value::Float(_) => "FLOAT",
            Value::String(_) => "STRING",
            Value::List(_) => "LIST",
            Value::Map(_) => "MAP",
            Value::Node(_) => "NODE",
            Value::Relationship(_) => "RELATIONSHIP",
            Value::Path(_) => "PATH",
        }
    }

    /// Whether the value may be stored as a property: `null`, a scalar, or a
    /// list of scalars of one kind (booleans, numbers or strings; integers
    /// and floats mix).
    pub fn is_property_value(&self) -> bool {
        // The kind of a storable scalar; `None` for anything else.
        fn kind(v: &Value) -> Option<u8> {
            match v {
                Value::Boolean(_) => Some(0),
                Value::Integer(_) | Value::Float(_) => Some(1),
                Value::String(_) => Some(2),
                _ => None,
            }
        }
        match self {
            Value::Null => true,
            Value::List(items) => {
                let first = items.first().map(kind);
                items
                    .iter()
                    .all(|v| kind(v).is_some() && Some(kind(v)) == first)
            }
            scalar => kind(scalar).is_some(),
        }
    }

    /// Cypher equality (`=`): `None` when the result is `null`.
    ///
    /// Integers and floats compare numerically, `NaN` equals nothing, and
    /// lists and maps compare element-wise with `null` propagation.
    #[must_use]
    pub fn cypher_eq(&self, other: &Value) -> Option<bool> {
        match (self, other) {
            (Value::Null, _) | (_, Value::Null) => None,
            (Value::Integer(a), Value::Integer(b)) => Some(a == b),
            (Value::Integer(_) | Value::Float(_), Value::Integer(_) | Value::Float(_)) => {
                Some(num_cmp(self, other) == Some(Ordering::Equal))
            }
            (Value::List(a), Value::List(b)) => {
                if a.len() != b.len() {
                    return Some(false);
                }
                all_eq(a.iter().zip(b))
            }
            (Value::Map(a), Value::Map(b)) => {
                if a.len() != b.len() || a.keys().ne(b.keys()) {
                    return Some(false);
                }
                all_eq(a.values().zip(b.values()))
            }
            _ => Some(self == other),
        }
    }

    /// Cypher comparison (`<`, `>`, …): `None` when the values are not
    /// comparable (different types, `null`, or `NaN`).
    #[must_use]
    pub fn cypher_cmp(&self, other: &Value) -> Option<Ordering> {
        match (self, other) {
            (Value::Integer(a), Value::Integer(b)) => Some(a.cmp(b)),
            (Value::Integer(_) | Value::Float(_), Value::Integer(_) | Value::Float(_)) => {
                num_cmp(self, other)
            }
            (Value::String(a), Value::String(b)) => Some(a.cmp(b)),
            (Value::Boolean(a), Value::Boolean(b)) => Some(a.cmp(b)),
            (Value::List(a), Value::List(b)) => {
                for (x, y) in a.iter().zip(b) {
                    match x.cypher_cmp(y)? {
                        Ordering::Equal => {}
                        other => return Some(other),
                    }
                }
                Some(a.len().cmp(&b.len()))
            }
            _ => None,
        }
    }

    /// The total order `ORDER BY`, `min` and `max` use: maps, nodes,
    /// relationships, lists, paths, strings, booleans, numbers (`NaN` last),
    /// then `null`.
    #[must_use]
    pub fn order(&self, other: &Value) -> Ordering {
        let rank = |v: &Value| match v {
            Value::Map(_) => 0,
            Value::Node(_) => 1,
            Value::Relationship(_) => 2,
            Value::List(_) => 3,
            Value::Path(_) => 4,
            Value::String(_) => 5,
            Value::Boolean(_) => 6,
            Value::Integer(_) | Value::Float(_) => 7,
            Value::Null => 8,
        };
        match (self, other) {
            (Value::Integer(a), Value::Integer(b)) => a.cmp(b),
            (Value::Integer(_) | Value::Float(_), Value::Integer(_) | Value::Float(_)) => {
                let nan = |v: &Value| matches!(v, Value::Float(f) if f.is_nan());
                match (nan(self), nan(other)) {
                    (true, true) => Ordering::Equal,
                    (true, false) => Ordering::Greater,
                    (false, true) => Ordering::Less,
                    (false, false) => num_cmp(self, other).unwrap_or(Ordering::Equal),
                }
            }
            (Value::String(a), Value::String(b)) => a.cmp(b),
            (Value::Boolean(a), Value::Boolean(b)) => a.cmp(b),
            (Value::List(a), Value::List(b)) => a
                .iter()
                .zip(b)
                .map(|(x, y)| x.order(y))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| a.len().cmp(&b.len())),
            (Value::Map(a), Value::Map(b)) => a
                .iter()
                .zip(b)
                .map(|((ka, va), (kb, vb))| ka.cmp(kb).then_with(|| va.order(vb)))
                .find(|o| o.is_ne())
                .unwrap_or_else(|| a.len().cmp(&b.len())),
            (Value::Node(a), Value::Node(b)) => a.cmp(b),
            (Value::Relationship(a), Value::Relationship(b)) => a.cmp(b),
            (Value::Path(a), Value::Path(b)) => a
                .nodes
                .cmp(&b.nodes)
                .then_with(|| a.relationships.cmp(&b.relationships)),
            _ => rank(self).cmp(&rank(other)),
        }
    }

    /// Equivalence used for grouping, `DISTINCT` and `UNION`: like `=`, but
    /// `null` equals `null` and `NaN` equals `NaN`.
    #[must_use]
    pub fn equivalent(&self, other: &Value) -> bool {
        self.order(other) == Ordering::Equal
    }

    /// The value as a float, if it is an integer or a float.
    ///
    /// Integers beyond 2^53 lose precision.
    pub(crate) fn as_f64(&self) -> Option<f64> {
        match self {
            Value::Integer(i) => Some(float_from_int(*i)),
            Value::Float(f) => Some(*f),
            _ => None,
        }
    }
}

/// Converts a length or an index to a Cypher integer.
///
/// # Panics
///
/// Never in practice: Rust allocations stay below `isize::MAX` bytes, so
/// every length fits in an `i64`.
pub(crate) fn int_from_len(n: usize) -> i64 {
    i64::try_from(n).expect("a length fits in i64: allocations stay below isize::MAX bytes")
}

/// Converts an integer to the nearest float, as Neo4j's `toFloat` does.
///
/// Integers beyond 2^53 round to the nearest representable float.
#[expect(
    clippy::cast_precision_loss,
    reason = "rounds to nearest like Java's long-to-double conversion, which Neo4j uses"
)]
pub(crate) fn float_from_int(i: i64) -> f64 {
    i as f64
}

/// Converts a length or a count to a float.
///
/// Counts stay below 2^53 in memory, so the conversion is exact.
pub(crate) fn float_from_len(n: usize) -> f64 {
    float_from_int(int_from_len(n))
}

/// Exact numeric comparison of integers and floats: no rounding through
/// `f64`, so integers beyond 2^53 keep their order. `None` involves `NaN`.
fn num_cmp(a: &Value, b: &Value) -> Option<Ordering> {
    match (a, b) {
        (Value::Integer(x), Value::Integer(y)) => Some(x.cmp(y)),
        (Value::Float(x), Value::Float(y)) => x.partial_cmp(y),
        (Value::Integer(i), Value::Float(f)) => int_float_cmp(*i, *f),
        (Value::Float(f), Value::Integer(i)) => int_float_cmp(*i, *f).map(Ordering::reverse),
        _ => None,
    }
}

/// Compares integer `i` with float `f` exactly. `None` if `f` is `NaN`.
fn int_float_cmp(i: i64, f: f64) -> Option<Ordering> {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    if f.is_nan() {
        return None;
    }
    if f >= TWO_POW_63 {
        return Some(Ordering::Less);
    }
    if f < -TWO_POW_63 {
        return Some(Ordering::Greater);
    }
    let whole = f.trunc();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "whole is integral and in -2^63..2^63, checked above, so it converts to i64 exactly"
    )]
    let whole_int = whole as i64;
    Some(i.cmp(&whole_int).then_with(|| {
        if f > whole {
            Ordering::Less
        } else if f < whole {
            Ordering::Greater
        } else {
            Ordering::Equal
        }
    }))
}

/// Cypher equality over all `pairs`, with three-valued logic: `false` if a
/// pair differs, else `None` if a pair compares with `null`, else `true`.
fn all_eq<'a>(pairs: impl Iterator<Item = (&'a Value, &'a Value)>) -> Option<bool> {
    let mut saw_null = false;
    for (a, b) in pairs {
        match a.cypher_eq(b) {
            Some(false) => return Some(false),
            None => saw_null = true,
            Some(true) => {}
        }
    }
    if saw_null { None } else { Some(true) }
}

impl fmt::Display for Value {
    /// Renders the value as a Cypher literal; graph elements render as
    /// `Node(i)`, `Relationship(i)` and `Path(...)`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Null => write!(f, "null"),
            Value::Boolean(b) => write!(f, "{b}"),
            Value::Integer(i) => write!(f, "{i}"),
            Value::Float(x) => f.write_str(&format_float(*x)),
            Value::String(s) => write_string_literal(s, f),
            Value::List(items) => {
                write!(f, "[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write!(f, "{item}")?;
                }
                write!(f, "]")
            }
            Value::Map(map) => {
                write!(f, "{{")?;
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        write!(f, ", ")?;
                    }
                    write_map_key(k, f)?;
                    write!(f, ": {v}")?;
                }
                write!(f, "}}")
            }
            Value::Node(n) => write!(f, "Node({})", n.index()),
            Value::Relationship(r) => write!(f, "Relationship({})", r.index()),
            Value::Path(p) => write!(f, "Path({:?}, {:?})", p.nodes, p.relationships),
        }
    }
}

/// Renders a float the way `toString` does, which follows Java's
/// `Double.toString`: decimal notation for magnitudes in `[10⁻³, 10⁷)`,
/// else scientific notation such as `1.0E20`. The digits are the shortest
/// that read back as `x`, but at least two: a one-digit value takes the
/// two-digit decimal nearest to `x` (`4.9E-324`). `NaN`, `Infinity` and
/// `-Infinity` name the special values.
pub(crate) fn format_float(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x > 0.0 { "Infinity" } else { "-Infinity" }.into();
    }

    let magnitude = x.abs();
    if magnitude == 0.0 || (1e-3..1e7).contains(&magnitude) {
        return format!("{x:?}");
    }
    let mut scientific = format!("{x:e}");
    if !scientific.contains('.') {
        scientific = format!("{x:.1e}");
    }

    scientific.replace('e', "E")
}

/// Writes `s` as a single-quoted Cypher string literal. Cypher string
/// literals cannot hold raw line breaks or other control characters, so
/// they are escaped, and the result reads back as `s`.
fn write_string_literal(s: &str, out: &mut impl fmt::Write) -> fmt::Result {
    out.write_char('\'')?;
    for c in s.chars() {
        match c {
            '\\' => out.write_str("\\\\")?,
            '\'' => out.write_str("\\'")?,
            '\n' => out.write_str("\\n")?,
            '\r' => out.write_str("\\r")?,
            '\t' => out.write_str("\\t")?,
            c if c.is_control() => write!(out, "\\U{:08X}", u32::from(c))?,
            c => out.write_char(c)?,
        }
    }

    out.write_char('\'')
}

/// Writes `key` as a Cypher map key. A plain identifier is written as it
/// is. Any other key is put in backticks, with each backtick doubled, so
/// the result reads back as `key`.
fn write_map_key(key: &str, out: &mut impl fmt::Write) -> fmt::Result {
    if is_plain_identifier(key) {
        return out.write_str(key);
    }

    out.write_char('`')?;
    out.write_str(&key.replace('`', "``"))?;
    out.write_char('`')
}

/// Whether `key` is a Cypher identifier that needs no backticks: a letter
/// or `_`, then letters, digits or `_`.
fn is_plain_identifier(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_alphabetic() || c == '_')
        && chars.all(|c| c.is_alphanumeric() || c == '_')
}

impl From<bool> for Value {
    fn from(v: bool) -> Self {
        Value::Boolean(v)
    }
}

impl From<i64> for Value {
    fn from(v: i64) -> Self {
        Value::Integer(v)
    }
}

impl From<i32> for Value {
    fn from(v: i32) -> Self {
        Value::Integer(v.into())
    }
}

impl From<f64> for Value {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}

impl From<&str> for Value {
    fn from(v: &str) -> Self {
        Value::String(v.to_owned())
    }
}

impl From<String> for Value {
    fn from(v: String) -> Self {
        Value::String(v)
    }
}

impl<T: Into<Value>> From<Vec<T>> for Value {
    fn from(v: Vec<T>) -> Self {
        Value::List(v.into_iter().map(Into::into).collect())
    }
}

impl From<NodeIndex> for Value {
    fn from(v: NodeIndex) -> Self {
        Value::Node(v)
    }
}

impl From<EdgeIndex> for Value {
    fn from(v: EdgeIndex) -> Self {
        Value::Relationship(v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equality_follows_cypher() {
        assert_eq!(Value::from(1).cypher_eq(&Value::from(1.0)), Some(true));
        assert_eq!(Value::Null.cypher_eq(&Value::Null), None);
        assert_eq!(
            Value::from(f64::NAN).cypher_eq(&Value::from(f64::NAN)),
            Some(false)
        );
        let with_null = Value::List(vec![Value::from(1), Value::Null]);
        assert_eq!(with_null.cypher_eq(&Value::from(vec![1, 2])), None);
        assert_eq!(with_null.cypher_eq(&Value::from(vec![2, 2])), Some(false));
        assert_eq!(Value::from("a").cypher_eq(&Value::from(1)), Some(false));
    }

    #[test]
    fn large_integers_compare_exactly_with_floats() {
        let big = 1_i64 << 53;
        let (int_above, float_at) = (Value::from(big + 1), Value::from(float_from_int(big)));
        assert_eq!(int_above.order(&float_at), Ordering::Greater);
        assert_eq!(int_above.cypher_eq(&float_at), Some(false));
        assert!(!int_above.equivalent(&float_at));
        assert_eq!(
            Value::from(i64::MAX).order(&Value::from(9.3e18)),
            Ordering::Less
        );
        assert_eq!(Value::from(2).order(&Value::from(2.5)), Ordering::Less);
        assert_eq!(Value::from(-2).order(&Value::from(-2.5)), Ordering::Greater);
        assert_eq!(Value::from(3).cypher_eq(&Value::from(3.0)), Some(true));
    }

    #[test]
    fn ordering_is_total() {
        let mut values = [
            Value::Null,
            Value::from(f64::NAN),
            Value::from(2),
            Value::from(1.5),
            Value::from(true),
            Value::from("a"),
            Value::from(vec![1]),
        ];
        values.sort_by(Value::order);
        assert_eq!(
            values.iter().map(Value::type_name).collect::<Vec<_>>(),
            [
                "LIST", "STRING", "BOOLEAN", "FLOAT", "INTEGER", "FLOAT", "NULL"
            ]
        );
        assert!(Value::Null.equivalent(&Value::Null));
        assert!(Value::from(1).equivalent(&Value::from(1.0)));
        assert!(!Value::from(1).equivalent(&Value::from(2)));
    }

    /// `Display` writes strings and floats as Cypher literals that read back.
    #[test]
    fn display_writes_cypher_literals() {
        assert_eq!(
            Value::from("it's\na\\b\u{1}").to_string(),
            "'it\\'s\\na\\\\b\\U00000001'"
        );
        assert_eq!(Value::from(1.0).to_string(), "1.0");
        assert_eq!(Value::from(f64::NAN).to_string(), "NaN");
        assert_eq!(Value::from(f64::NEG_INFINITY).to_string(), "-Infinity");
    }

    /// Floats render as Java's `Double.toString` does, as Neo4j 2026.10
    /// shows.
    #[test]
    fn floats_render_like_java() {
        for (x, text) in [
            (1e7, "1.0E7"),
            (9_999_999.0, "9999999.0"),
            (0.001, "0.001"),
            (0.0009, "9.0E-4"),
            (-1.5e-10, "-1.5E-10"),
            (123_456_789.0, "1.23456789E8"),
            (1e100, "1.0E100"),
            (-0.0, "-0.0"),
            (f64::from_bits(1), "4.9E-324"),
            (f64::from_bits(2), "9.9E-324"),
            (1.5e-323, "1.5E-323"),
        ] {
            assert_eq!(format_float(x), text);
        }
    }

    /// `Display` puts map keys in backticks when they are not identifiers.
    #[test]
    fn display_quotes_map_keys() {
        let map = Value::Map(
            [("plain_1", 1), ("a b", 2), ("x`y", 3), ("", 4)]
                .into_iter()
                .map(|(k, v)| (k.to_owned(), Value::from(v)))
                .collect(),
        );
        assert_eq!(map.to_string(), "{``: 4, `a b`: 2, plain_1: 1, `x``y`: 3}");
    }
}

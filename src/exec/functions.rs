//! Scalar and aggregate functions, resolved from their name once when a query
//! is prepared.

use std::collections::BTreeSet;

mod vector;

use super::Ordered;
use crate::error::CypherError;
use crate::value::{Value, float_from_int, float_from_len, format_float, int_from_len};

/// A function the engine implements.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Function {
    /// A function on single values, evaluated once per row.
    Scalar(Scalar),
    /// A function that folds the values of a group into one value.
    Aggregate(Aggregate),
}

/// An aggregate function.
///
/// All aggregates ignore `null` values. [`Accumulator`] computes them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Aggregate {
    /// `count(x)`: the number of non-null values. `count(*)` counts every row.
    Count,
    /// `sum(x)`: an integer for integer input, else a float. `0` for no values.
    Sum,
    /// `avg(x)`: the arithmetic mean as a float. `null` for no values.
    Avg,
    /// `min(x)`: the smallest value in Cypher order. `null` for no values.
    Min,
    /// `max(x)`: the largest value in Cypher order. `null` for no values.
    Max,
    /// `collect(x)`: a list of the non-null values, in input order.
    Collect,
    /// `stDev(x)`: the sample standard deviation (divides by n - 1).
    StDev,
    /// `stDevP(x)`: the population standard deviation (divides by n).
    StDevP,
    /// `var(x)`: the sample variance (divides by n - 1).
    Var,
    /// `varP(x)`: the population variance (divides by n).
    VarP,
    /// `percentileCont(x, p)`: the percentile `p`, interpolated linearly between two values.
    PercentileCont,
    /// `percentileDisc(x, p)`: the percentile `p`, as the nearest input value.
    PercentileDisc,
}

/// A scalar function.
///
/// Most of these return `null` for a `null` argument. [`call`] evaluates them. The
/// executor evaluates the functions on graph elements and `timestamp()`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Scalar {
    // Graph elements and paths, evaluated by the executor.
    /// `exists(x)`: whether `x` is not `null`, or whether a pattern `x` matches.
    Exists,
    /// `id(x)`: the internal index of a node or relationship.
    Id,
    /// `labels(n)`: the labels of a node.
    Labels,
    /// `type(r)`: the type of a relationship.
    Type,
    /// `properties(x)`: the properties of a node, relationship or map, as a map.
    Properties,
    /// `keys(x)`: the property keys of a node, relationship or map.
    Keys,
    /// `startNode(r)`: the start node of a relationship.
    StartNode,
    /// `endNode(r)`: the end node of a relationship.
    EndNode,
    /// `nodes(p)`: the nodes of a path.
    Nodes,
    /// `relationships(p)`: the relationships of a path.
    Relationships,
    /// `length(x)`: the number of relationships in a path, or `size(x)` for a string or list.
    Length,
    // Values.
    /// `coalesce(x, …)`: the first non-null argument, or `null`.
    Coalesce,
    /// `size(x)`: the number of elements of a list, or of characters of a string.
    Size,
    /// `head(l)`: the first element of a list, or `null` for an empty list.
    Head,
    /// `last(l)`: the last element of a list, or `null` for an empty list.
    Last,
    /// `tail(l)`: the list without its first element.
    Tail,
    /// `range(start, end[, step])`: the integers from `start` to `end`, both included.
    Range,
    /// `reverse(x)`: a list or a string in reverse order.
    Reverse,
    /// `toBoolean(x)`: a boolean from a boolean, string or integer. `null` for an unknown string.
    ToBoolean,
    /// `toInteger(x)`: an integer from a number, boolean or string. `null` for an unknown string.
    ToInteger,
    /// `toFloat(x)`: a float from a number or string. `null` for an unknown string.
    ToFloat,
    /// `toString(x)`: the string form of a string, number or boolean.
    ToString,
    /// `toUpper(s)`: the string in upper case. `upper(s)` is an alias.
    ToUpper,
    /// `toLower(s)`: the string in lower case. `lower(s)` is an alias.
    ToLower,
    /// `trim(s[, chars])`: the string without leading and trailing whitespace or `chars`.
    Trim,
    /// `lTrim(s[, chars])`: the string without leading whitespace or `chars`.
    LTrim,
    /// `rTrim(s[, chars])`: the string without trailing whitespace or `chars`.
    RTrim,
    /// `substring(s, start[, length])`: a part of the string, in characters from index 0.
    Substring,
    /// `left(s, n)`: the first `n` characters of the string.
    Left,
    /// `right(s, n)`: the last `n` characters of the string.
    Right,
    /// `replace(s, from, to)`: the string with every `from` replaced by `to`.
    Replace,
    /// `split(s, delimiter)`: the parts of the string between the delimiters, as a list.
    Split,
    /// `abs(x)`: the absolute value of a number.
    Abs,
    /// `ceil(x)`: the smallest integral float not less than `x`.
    Ceil,
    /// `floor(x)`: the largest integral float not greater than `x`.
    Floor,
    /// `round(x[, precision[, mode]])`: the number rounded to `precision` decimal places.
    Round,
    /// `sign(x)`: the sign of a number as `-1`, `0` or `1`.
    Sign,
    /// `sqrt(x)`: the square root.
    Sqrt,
    /// `exp(x)`: `e` raised to the power `x`.
    Exp,
    /// `log(x)`: the natural logarithm.
    Log,
    /// `log10(x)`: the base-10 logarithm.
    Log10,
    /// `e()`: Euler's number.
    E,
    /// `pi()`: the number pi.
    Pi,
    /// `sin(x)`: the sine of an angle in radians.
    Sin,
    /// `cos(x)`: the cosine of an angle in radians.
    Cos,
    /// `tan(x)`: the tangent of an angle in radians.
    Tan,
    /// `cot(x)`: the cotangent of an angle in radians.
    Cot,
    /// `asin(x)`: the arcsine, in radians.
    Asin,
    /// `acos(x)`: the arccosine, in radians.
    Acos,
    /// `atan(x)`: the arctangent, in radians.
    Atan,
    /// `atan2(y, x)`: the arctangent of `y / x` in radians, with the quadrant from both signs.
    Atan2,
    /// `degrees(x)`: radians converted to degrees.
    Degrees,
    /// `radians(x)`: degrees converted to radians.
    Radians,
    /// `haversin(x)`: half the versine of `x`, `(1 - cos(x)) / 2`.
    Haversin,
    /// `cosh(x)`: the hyperbolic cosine.
    Cosh,
    /// `sinh(x)`: the hyperbolic sine.
    Sinh,
    /// `tanh(x)`: the hyperbolic tangent.
    Tanh,
    /// `coth(x)`: the hyperbolic cotangent, `cosh(x) / sinh(x)`; `NaN` for 0.
    Coth,
    /// `normalize(s[, form])`: the string in a Unicode normal form, `NFC`
    /// by default.
    Normalize,
    /// `vector.similarity.cosine(a, b)`: `(1 + cos θ) / 2` for the angle θ
    /// between two vectors.
    VectorCosine,
    /// `vector.similarity.euclidean(a, b)`: `1 / (1 + d²)` for the euclidean
    /// distance `d` between two vectors.
    VectorEuclidean,
    /// `rand()`: a random float in `[0, 1)`.
    Rand,
    /// `toBooleanOrNull(x)`: like `toBoolean`, but `null` for an unsupported type.
    ToBooleanOrNull,
    /// `toIntegerOrNull(x)`: like `toInteger`, but `null` for an unsupported type.
    ToIntegerOrNull,
    /// `toFloatOrNull(x)`: like `toFloat`, but `null` for an unsupported type.
    ToFloatOrNull,
    /// `toStringOrNull(x)`: like `toString`, but `null` for an unsupported type.
    ToStringOrNull,
    /// `toBooleanList(l)`: each element through `toBooleanOrNull`.
    ToBooleanList,
    /// `toIntegerList(l)`: each element through `toIntegerOrNull`.
    ToIntegerList,
    /// `toFloatList(l)`: each element through `toFloatOrNull`.
    ToFloatList,
    /// `toStringList(l)`: each element through `toStringOrNull`.
    ToStringList,
    /// `isEmpty(x)`: whether a list, map or string is empty.
    IsEmpty,
    /// `isNaN(x)`: whether a number is NaN. Always `false` for an integer.
    IsNaN,
    /// `char_length(s)`: the number of characters. `character_length(s)` is an alias.
    CharLength,
    /// `nullIf(a, b)`: `null` when `a` equals `b`, else `a`.
    NullIf,
    /// `btrim(s[, chars])`: like `trim`, the string without whitespace or `chars` on both ends.
    BTrim,
    /// `elementId(x)`: a string ID of a node or relationship, e.g. `node:3`.
    ElementId,
    /// `randomUUID()`: a random version 4 UUID, as a string.
    RandomUuid,
    /// `valueType(x)`: the GQL type of the value, e.g. `INTEGER NOT NULL`.
    ValueType,
    // Evaluated by the executor: fixed for the whole query.
    /// `timestamp()`: the milliseconds since the Unix epoch, fixed for the whole query.
    Timestamp,
}

/// Scalar functions by their Cypher name.
const SCALARS: &[(&str, Scalar)] = &[
    ("exists", Scalar::Exists),
    ("id", Scalar::Id),
    ("labels", Scalar::Labels),
    ("type", Scalar::Type),
    ("properties", Scalar::Properties),
    ("keys", Scalar::Keys),
    ("startNode", Scalar::StartNode),
    ("endNode", Scalar::EndNode),
    ("nodes", Scalar::Nodes),
    ("relationships", Scalar::Relationships),
    ("length", Scalar::Length),
    ("coalesce", Scalar::Coalesce),
    ("size", Scalar::Size),
    ("head", Scalar::Head),
    ("last", Scalar::Last),
    ("tail", Scalar::Tail),
    ("range", Scalar::Range),
    ("reverse", Scalar::Reverse),
    ("toBoolean", Scalar::ToBoolean),
    ("toInteger", Scalar::ToInteger),
    ("toFloat", Scalar::ToFloat),
    ("toString", Scalar::ToString),
    ("toUpper", Scalar::ToUpper),
    ("toLower", Scalar::ToLower),
    ("trim", Scalar::Trim),
    ("lTrim", Scalar::LTrim),
    ("rTrim", Scalar::RTrim),
    ("substring", Scalar::Substring),
    ("left", Scalar::Left),
    ("right", Scalar::Right),
    ("replace", Scalar::Replace),
    ("split", Scalar::Split),
    ("abs", Scalar::Abs),
    ("ceil", Scalar::Ceil),
    ("floor", Scalar::Floor),
    ("round", Scalar::Round),
    ("sign", Scalar::Sign),
    ("sqrt", Scalar::Sqrt),
    ("exp", Scalar::Exp),
    ("log", Scalar::Log),
    ("log10", Scalar::Log10),
    ("e", Scalar::E),
    ("pi", Scalar::Pi),
    ("sin", Scalar::Sin),
    ("cos", Scalar::Cos),
    ("tan", Scalar::Tan),
    ("cot", Scalar::Cot),
    ("asin", Scalar::Asin),
    ("acos", Scalar::Acos),
    ("atan", Scalar::Atan),
    ("atan2", Scalar::Atan2),
    ("degrees", Scalar::Degrees),
    ("radians", Scalar::Radians),
    ("haversin", Scalar::Haversin),
    ("cosh", Scalar::Cosh),
    ("sinh", Scalar::Sinh),
    ("tanh", Scalar::Tanh),
    ("coth", Scalar::Coth),
    ("normalize", Scalar::Normalize),
    ("vector.similarity.cosine", Scalar::VectorCosine),
    ("vector.similarity.euclidean", Scalar::VectorEuclidean),
    ("rand", Scalar::Rand),
    ("toBooleanOrNull", Scalar::ToBooleanOrNull),
    ("toIntegerOrNull", Scalar::ToIntegerOrNull),
    ("toFloatOrNull", Scalar::ToFloatOrNull),
    ("toStringOrNull", Scalar::ToStringOrNull),
    ("toBooleanList", Scalar::ToBooleanList),
    ("toIntegerList", Scalar::ToIntegerList),
    ("toFloatList", Scalar::ToFloatList),
    ("toStringList", Scalar::ToStringList),
    ("isEmpty", Scalar::IsEmpty),
    ("isNaN", Scalar::IsNaN),
    ("char_length", Scalar::CharLength),
    ("character_length", Scalar::CharLength),
    ("nullIf", Scalar::NullIf),
    ("lower", Scalar::ToLower),
    ("upper", Scalar::ToUpper),
    ("btrim", Scalar::BTrim),
    ("elementId", Scalar::ElementId),
    ("randomUUID", Scalar::RandomUuid),
    ("valueType", Scalar::ValueType),
    ("timestamp", Scalar::Timestamp),
];

/// Aggregate functions by their Cypher name.
const AGGREGATES: &[(&str, Aggregate)] = &[
    ("count", Aggregate::Count),
    ("sum", Aggregate::Sum),
    ("avg", Aggregate::Avg),
    ("min", Aggregate::Min),
    ("max", Aggregate::Max),
    ("collect", Aggregate::Collect),
    ("stDev", Aggregate::StDev),
    ("stDevP", Aggregate::StDevP),
    ("var", Aggregate::Var),
    ("varP", Aggregate::VarP),
    ("percentileCont", Aggregate::PercentileCont),
    ("percentileDisc", Aggregate::PercentileDisc),
];

/// Finds the function for `name` in `table`, ignoring ASCII case like Cypher does.
fn lookup<T: Copy>(table: &[(&str, T)], name: &str) -> Option<T> {
    table
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, f)| *f)
}

impl Aggregate {
    /// The Cypher name, for error messages.
    fn name(self) -> &'static str {
        AGGREGATES
            .iter()
            .find(|(_, f)| *f == self)
            .map_or("aggregate", |(name, _)| name)
    }

    /// Checks the argument count: `count(*)` has none, percentiles take the
    /// value and the percentile, every other aggregate one value.
    pub(crate) fn check_arity(self, args: usize) -> Result<(), CypherError> {
        let ok = match self {
            Aggregate::Count => args <= 1,
            Aggregate::PercentileCont | Aggregate::PercentileDisc => args == 2,
            _ => args == 1,
        };
        if ok {
            Ok(())
        } else {
            Err(CypherError::InvalidQuery(format!(
                "{self:?}() does not take {args} argument(s)"
            )))
        }
    }

    /// Whether the aggregate takes a second argument, the percentile.
    fn is_percentile(self) -> bool {
        matches!(self, Aggregate::PercentileCont | Aggregate::PercentileDisc)
    }
}

impl Scalar {
    /// The Cypher name, for error messages.
    fn name(self) -> &'static str {
        SCALARS
            .iter()
            .find(|(_, f)| *f == self)
            .map_or("function", |(name, _)| name)
    }
}

impl Function {
    /// Resolves a function name, ignoring case like Cypher does.
    pub(crate) fn resolve(name: &str) -> Result<Self, CypherError> {
        lookup(AGGREGATES, name)
            .map(Function::Aggregate)
            .or_else(|| lookup(SCALARS, name).map(Function::Scalar))
            .ok_or_else(|| CypherError::Unsupported(format!("function {name}()")))
    }
}

/// The error for a `function` call with an argument of the wrong type.
fn type_error(function: &str, value: &Value) -> CypherError {
    CypherError::TypeMismatch(format!(
        "{function}() does not accept {}",
        value.type_name()
    ))
}

/// Checks that `function` got exactly `n` arguments.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for any other argument count.
fn arity(function: &str, args: &[Value], n: usize) -> Result<(), CypherError> {
    if args.len() == n {
        Ok(())
    } else {
        Err(CypherError::InvalidQuery(format!(
            "{function}() expects {n} argument(s), got {}",
            args.len()
        )))
    }
}

/// `x` truncated towards zero; `None` when that does not fit an `i64` (or `x`
/// is not finite).
fn to_i64(x: f64) -> Option<i64> {
    const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;
    let t = x.trunc();
    #[expect(
        clippy::cast_possible_truncation,
        reason = "t is integral and in -2^63..2^63, checked first, so it converts to i64 exactly"
    )]
    (-TWO_POW_63..TWO_POW_63).contains(&t).then_some(t as i64)
}

/// Parses a float like Java's `Double.parseDouble`, which Neo4j uses: Rust
/// also reads `inf`, `infinity` and `nan` in any case, Java only `Infinity`
/// and `NaN`.
fn parse_float(s: &str) -> Option<f64> {
    let lower = s.to_ascii_lowercase();
    if lower.contains("inf") || lower.contains("nan") {
        let unsigned = s.trim_start_matches(['+', '-']);
        if unsigned != "Infinity" && unsigned != "NaN" {
            return None;
        }
    }
    s.parse().ok()
}

/// Reads an integer argument of `function`. A float with no fractional part also counts.
///
/// # Errors
///
/// [`CypherError::RuntimeError`] for a float out of the `i64` range,
/// and [`CypherError::TypeMismatch`] for any other type.
/// A `null` argument gives `Ok(None)`.
fn int_arg(function: &str, value: &Value) -> Result<Option<i64>, CypherError> {
    match value {
        Value::Null => Ok(None),
        Value::Integer(i) => Ok(Some(*i)),
        Value::Float(f) if f.fract() == 0.0 => to_i64(*f)
            .map(Some)
            .ok_or_else(|| CypherError::RuntimeError("integer overflow".into())),
        other => Err(type_error(function, other)),
    }
}

/// Applies the float function `f` to the single numeric argument of `name`.
///
/// An integer argument converts to a float first. A `null` argument gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a number.
fn float_fn(name: &str, args: &[Value], f: impl Fn(f64) -> f64) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        v => v
            .as_f64()
            .map(|x| Value::Float(f(x)))
            .ok_or_else(|| type_error(name, v)),
    }
}

/// Applies the string function `f` to the single string argument of `name`.
///
/// A `null` argument gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a string.
fn string_fn(name: &str, args: &[Value], f: impl Fn(&str) -> String) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::String(s) => Ok(Value::String(f(s))),
        v => Err(type_error(name, v)),
    }
}

/// The plain conversion behind an `…OrNull` or `…List` function.
fn conversion(f: Scalar) -> Scalar {
    use Scalar as S;
    match f {
        S::ToBooleanOrNull | S::ToBooleanList => S::ToBoolean,
        S::ToIntegerOrNull | S::ToIntegerList => S::ToInteger,
        S::ToFloatOrNull | S::ToFloatList => S::ToFloat,
        S::ToStringOrNull | S::ToStringList => S::ToString,
        other => unreachable!("{other:?} is not an OrNull or List conversion"),
    }
}

/// Runs a conversion, giving `null` for a value of a type it cannot convert.
fn convert_or_null(f: Scalar, value: Value) -> Result<Value, CypherError> {
    match call(f, vec![value]) {
        Err(CypherError::TypeMismatch(_)) => Ok(Value::Null),
        result => result,
    }
}

/// `trim`, `ltrim`, `rtrim` and `btrim`: whitespace, or any of the characters
/// of the second argument, removed from one or both ends. An empty second
/// argument removes nothing.
fn trim(f: Scalar, args: &[Value]) -> Result<Value, CypherError> {
    let name = f.name();
    if args.is_empty() || args.len() > 2 {
        return Err(CypherError::InvalidQuery(format!(
            "{name}() expects 1 or 2 arguments, got {}",
            args.len()
        )));
    }
    if args.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }
    let Value::String(s) = &args[0] else {
        return Err(type_error(name, &args[0]));
    };
    let trim_chars = match args.get(1) {
        None => None,
        Some(Value::String(t)) => Some(t.as_str()),
        Some(v) => return Err(type_error(name, v)),
    };
    let strip = |c: char| trim_chars.map_or(c.is_whitespace(), |t| t.contains(c));
    Ok(Value::String(
        match f {
            Scalar::LTrim => s.trim_start_matches(strip),
            Scalar::RTrim => s.trim_end_matches(strip),
            _ => s.trim_matches(strip),
        }
        .to_owned(),
    ))
}

/// `split`: cuts `s` at the earliest match of any delimiter; when several
/// match at the same position, the first in `delimiters` wins. An empty
/// delimiter splits between characters (`split('abc', '')` is
/// `['a', 'b', 'c']`). The manual leaves both cases open; these are this
/// engine's rules, applied alike to one delimiter and to a list.
fn split_any(s: &str, delimiters: &[&str]) -> Vec<Value> {
    let between_chars = delimiters.iter().any(|d| d.is_empty());
    let mut parts = Vec::new();
    let (mut start, mut i) = (0, 0);
    // Whether the last cut was a delimiter, which leaves an empty last part.
    let mut cut_at_delimiter = false;
    while i < s.len() {
        if let Some(d) = delimiters
            .iter()
            .find(|d| !d.is_empty() && s[i..].starts_with(**d))
        {
            parts.push(Value::from(&s[start..i]));
            i += d.len();
            start = i;
            cut_at_delimiter = true;
            continue;
        }
        // An empty delimiter separates this character from the previous one,
        // unless a delimiter already did.
        if between_chars && i > start {
            parts.push(Value::from(&s[start..i]));
            start = i;
        }
        i += s[i..].chars().next().map_or(1, char::len_utf8);
        cut_at_delimiter = false;
    }
    if !between_chars || start < s.len() || cut_at_delimiter || parts.is_empty() {
        parts.push(Value::from(&s[start..]));
    }
    parts
}

/// How `round(x, precision, mode)` treats the digits it drops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RoundingMode {
    /// Away from zero.
    Up,
    /// Towards zero.
    Down,
    /// Towards positive infinity.
    Ceiling,
    /// Towards negative infinity.
    Floor,
    /// To the nearest; ties away from zero.
    HalfUp,
    /// To the nearest; ties towards zero.
    HalfDown,
    /// To the nearest; ties to the even neighbour.
    HalfEven,
}

/// `round(x[, precision[, mode]])`.
fn round(args: &[Value]) -> Result<Value, CypherError> {
    if !(1..=3).contains(&args.len()) {
        return Err(CypherError::InvalidQuery(format!(
            "round() expects 1 to 3 arguments, got {}",
            args.len()
        )));
    }
    if args.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }
    let x = args[0]
        .as_f64()
        .ok_or_else(|| type_error("round", &args[0]))?;
    // A float precision is truncated, as Neo4j does.
    let precision = match args.get(1) {
        Some(Value::Float(p)) => to_i64(*p).ok_or_else(|| type_error("round", &args[1]))?,
        Some(p) => int_arg("round", p)?.unwrap_or(0),
        None => 0,
    };
    // Neo4j rejects a negative precision, in Cypher 5 and Cypher 25 alike.
    if precision < 0 {
        return Err(CypherError::RuntimeError(format!(
            "round() precision cannot be negative, got {precision}"
        )));
    }
    let mode = match args.get(2) {
        None => None,
        Some(Value::String(m)) => Some(match m.as_str() {
            "UP" => RoundingMode::Up,
            "DOWN" => RoundingMode::Down,
            "CEILING" => RoundingMode::Ceiling,
            "FLOOR" => RoundingMode::Floor,
            "HALF_UP" => RoundingMode::HalfUp,
            "HALF_DOWN" => RoundingMode::HalfDown,
            "HALF_EVEN" => RoundingMode::HalfEven,
            other => {
                return Err(CypherError::RuntimeError(format!(
                    "unknown rounding mode '{other}'"
                )));
            }
        }),
        Some(v) => return Err(type_error("round", v)),
    };
    Ok(Value::Float(match mode {
        // Without a mode, whole numbers keep Cypher's classic rounding of
        // ties towards positive infinity, also with an explicit precision of
        // 0: the manual gives `round(-1.5)` and `round(-1.5, 0)` as -1.0. Any
        // other precision rounds ties away from zero (`round(-1.55, 1)` is
        // -1.6).
        // `x - floor` is exact; `(x + 0.5).floor()` would round twice.
        None if precision == 0 => {
            let f = x.floor();
            if x - f >= 0.5 { f + 1.0 } else { f }
        }
        None => round_decimal(x, precision, RoundingMode::HalfUp),
        Some(mode) => round_decimal(x, precision, mode),
    }))
}

/// Rounds `x` to `precision` decimal places. It works on the shortest decimal form of `x`, like Java's
/// `BigDecimal.valueOf(double)`, so `2.675` rounds to `2.68` although the
/// nearest double is slightly below 2.675.
fn round_decimal(x: f64, precision: i64, mode: RoundingMode) -> f64 {
    use std::cmp::Ordering;
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    let negative = x < 0.0;
    // `d.ddd…e<exp>`: digit `i` has the place value 10^(exp - i).
    let formatted = format!("{:e}", x.abs());
    let (mantissa, exp) = formatted.split_once('e').expect("exponent notation");
    let exp: i64 = exp.parse().expect("integer exponent");
    let digits: Vec<u8> = mantissa
        .bytes()
        .filter(u8::is_ascii_digit)
        .map(|b| b - b'0')
        .collect();
    // How many digits have a place value of at least 10^-precision.
    let keep = exp.saturating_add(precision).saturating_add(1);
    if keep >= int_from_len(digits.len()) {
        return x;
    }
    let (kept, dropped) = digits.split_at(usize::try_from(keep).unwrap_or(0));
    // The first dropped digit sits right below the last kept place; when
    // `keep` is negative, zeros precede all digits.
    let (first, rest_nonzero) = if keep < 0 {
        (0, true)
    } else {
        (dropped[0], dropped[1..].iter().any(|&d| d != 0))
    };
    // The dropped part compared with half a unit of the last kept place.
    let half = match first.cmp(&5) {
        Ordering::Equal if rest_nonzero => Ordering::Greater,
        other => other,
    };
    let inexact = first != 0 || rest_nonzero;
    // At most 17 significant digits, so this fits.
    let mut value = kept.iter().fold(0u64, |v, &d| v * 10 + u64::from(d));
    let up = match mode {
        RoundingMode::Up => inexact,
        RoundingMode::Down => false,
        RoundingMode::Ceiling => inexact && !negative,
        RoundingMode::Floor => inexact && negative,
        RoundingMode::HalfUp => half != Ordering::Less,
        RoundingMode::HalfDown => half == Ordering::Greater,
        RoundingMode::HalfEven => {
            half == Ordering::Greater || (half == Ordering::Equal && value % 2 == 1)
        }
    };
    if up {
        value += 1;
    }
    let magnitude: f64 = format!("{value}e{}", precision.saturating_neg())
        .parse()
        .expect("decimal literal");
    if negative && value != 0 {
        -magnitude
    } else {
        magnitude
    }
}

/// Calls a scalar function that only needs its argument values. Functions on
/// graph elements are evaluated by the executor.
///
/// # Panics
///
/// If `f` is a function that the executor evaluates. The executor never
/// passes one.
#[expect(
    clippy::too_many_lines,
    reason = "the match names every Scalar variant, so a new variant fails to compile until it has an arm"
)]
pub(crate) fn call(f: Scalar, args: Vec<Value>) -> Result<Value, CypherError> {
    use Scalar as S;
    if let Some(op) = float_op(f) {
        return float_fn(f.name(), &args, op);
    }

    let name = f.name();
    match f {
        S::Coalesce => Ok(args.into_iter().find(|v| !v.is_null()).unwrap_or_default()),
        S::Size => size(name, &args),
        S::Head | S::Last => head_or_last(f, &args),
        S::Tail => tail(name, &args),
        S::Reverse => reverse(name, &args),
        S::Range => range(&args),
        S::ToBoolean => to_boolean(name, &args),
        S::ToInteger => to_integer(name, &args),
        S::ToFloat => to_float(name, &args),
        S::ToString => to_cypher_string(name, &args),
        S::ToUpper => string_fn(name, &args, str::to_uppercase),
        S::ToLower => string_fn(name, &args, str::to_lowercase),
        S::Trim | S::LTrim | S::RTrim | S::BTrim => trim(f, &args),
        S::Substring => substring(&args),
        S::Left | S::Right => left_or_right(f, &args),
        S::Replace => replace(name, &args),
        S::Split => split(name, &args),
        S::Abs => abs(name, &args),
        S::Sign => sign(name, &args),
        S::Round => round(&args),
        S::Atan2 => atan2(name, &args),
        S::E => Ok(Value::Float(std::f64::consts::E)),
        S::Pi => Ok(Value::Float(std::f64::consts::PI)),
        S::Rand => Ok(rand()),
        S::ToBooleanOrNull | S::ToIntegerOrNull | S::ToFloatOrNull | S::ToStringOrNull => {
            to_or_null(f, args)
        }
        S::ToBooleanList | S::ToIntegerList | S::ToFloatList | S::ToStringList => to_list(f, args),
        S::IsEmpty => is_empty(name, &args),
        S::IsNaN => is_nan(name, &args),
        S::CharLength => char_length(name, &args),
        S::ElementId => element_id(name, &args),
        S::ValueType => {
            arity(name, &args, 1).map(|()| Value::String(super::value_type::value_type(&args[0])))
        }
        S::RandomUuid => arity(name, &args, 0).map(|()| Value::String(random_uuid())),
        S::NullIf => null_if(name, args),
        S::Normalize => normalize(name, &args),
        S::VectorCosine => vector::similarity(name, vector::Similarity::Cosine, &args),
        S::VectorEuclidean => vector::similarity(name, vector::Similarity::Euclidean, &args),
        // `float_op` above handles these.
        S::Acos
        | S::Asin
        | S::Atan
        | S::Ceil
        | S::Cos
        | S::Cot
        | S::Degrees
        | S::Exp
        | S::Floor
        | S::Haversin
        | S::Cosh
        | S::Sinh
        | S::Tanh
        | S::Coth
        | S::Log
        | S::Log10
        | S::Radians
        | S::Sin
        | S::Sqrt
        | S::Tan => unreachable!("{f:?} is a unary float function, handled by float_op"),
        S::Exists
        | S::Id
        | S::Labels
        | S::Type
        | S::Properties
        | S::Keys
        | S::StartNode
        | S::EndNode
        | S::Nodes
        | S::Relationships
        | S::Length
        | S::Timestamp => {
            unreachable!("{f:?} is evaluated by the executor")
        }
    }
}

/// The float operation behind a unary float function, or `None` for any other function.
///
/// [`call`] applies the operation through [`float_fn`].
fn float_op(f: Scalar) -> Option<fn(f64) -> f64> {
    use Scalar as S;
    Some(match f {
        S::Ceil => f64::ceil,
        S::Floor => f64::floor,
        S::Sqrt => f64::sqrt,
        S::Exp => f64::exp,
        S::Log => f64::ln,
        S::Log10 => f64::log10,
        S::Sin => f64::sin,
        S::Cos => f64::cos,
        S::Tan => f64::tan,
        S::Cot => |x| 1.0 / x.tan(),
        S::Asin => f64::asin,
        S::Acos => f64::acos,
        S::Atan => f64::atan,
        S::Degrees => f64::to_degrees,
        S::Radians => f64::to_radians,
        S::Haversin => |x| (1.0 - x.cos()) / 2.0,
        S::Cosh => f64::cosh,
        S::Sinh => f64::sinh,
        S::Tanh => f64::tanh,
        // Neo4j gives `NaN` for 0, not an infinity.
        S::Coth => |x| {
            if x == 0.0 {
                f64::NAN
            } else {
                x.cosh() / x.sinh()
            }
        },
        _ => return None,
    })
}

/// `normalize(s[, form])`: `s` in the Unicode normal form `form` (`'NFC'`,
/// `'NFD'`, `'NFKC'` or `'NFKD'`), `NFC` by default.
///
/// A `null` string gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1 or 2 and
/// for an unknown normal form, and [`CypherError::TypeMismatch`] for a
/// string or form that is not a string.
fn normalize(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    use unicode_normalization::UnicodeNormalization as _;
    let (s, form) = match args {
        [s] => (s, "NFC"),
        [s, Value::String(form)] => (s, form.as_str()),
        [_, other] => return Err(type_error(name, other)),
        _ => {
            return Err(CypherError::InvalidQuery(format!(
                "{name}() expects 1 or 2 arguments, got {}",
                args.len()
            )));
        }
    };
    let s = match s {
        Value::Null => return Ok(Value::Null),
        Value::String(s) => s,
        other => return Err(type_error(name, other)),
    };

    Ok(Value::String(match form {
        "NFC" => s.nfc().collect(),
        "NFD" => s.nfd().collect(),
        "NFKC" => s.nfkc().collect(),
        "NFKD" => s.nfkd().collect(),
        _ => {
            return Err(CypherError::InvalidQuery(format!(
                "{name}(): invalid normal form, expected NFC, NFD, NFKC or NFKD"
            )));
        }
    }))
}

/// `size(x)`: the number of elements of a list, or of characters of a string.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a list or a string.
fn size(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::List(l) => Ok(Value::Integer(int_from_len(l.len()))),
        Value::String(s) => Ok(Value::Integer(int_from_len(s.chars().count()))),
        v => Err(type_error("size", v)),
    }
}

/// `head(l)` and `last(l)`: the first or the last element of a list.
///
/// An empty list gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a list.
fn head_or_last(f: Scalar, args: &[Value]) -> Result<Value, CypherError> {
    let name = f.name();
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::List(l) => Ok(if f == Scalar::Head {
            l.first()
        } else {
            l.last()
        }
        .cloned()
        .unwrap_or_default()),
        v => Err(type_error(name, v)),
    }
}

/// `tail(l)`: the list without its first element.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a list.
fn tail(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::List(l) => Ok(Value::List(l.iter().skip(1).cloned().collect())),
        v => Err(type_error("tail", v)),
    }
}

/// `reverse(x)`: a list or a string in reverse order.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a list or a string.
fn reverse(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::List(l) => Ok(Value::List(l.iter().rev().cloned().collect())),
        Value::String(s) => Ok(Value::String(s.chars().rev().collect())),
        v => Err(type_error("reverse", v)),
    }
}

/// `range(start, end[, step])`: the integers from `start` to `end`, both included.
///
/// A `null` argument gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for fewer than 2 or more than 3 arguments,
/// [`CypherError::TypeMismatch`] for an argument that is not an integer, and
/// [`CypherError::RuntimeError`] for a step of 0.
fn range(args: &[Value]) -> Result<Value, CypherError> {
    if !(2..=3).contains(&args.len()) {
        return Err(CypherError::InvalidQuery(
            "range() expects 2 or 3 arguments".into(),
        ));
    }

    if args.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }

    let (start, end) = (range_int(&args[0])?, range_int(&args[1])?);
    let step = args.get(2).map(range_int).transpose()?.unwrap_or(1);
    if step == 0 {
        return Err(CypherError::RuntimeError(
            "range() step must not be 0".into(),
        ));
    }

    Ok(Value::List(range_values(start, end, step)))
}

/// Reads one integer argument of `range`.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a value that is not an integer.
fn range_int(value: &Value) -> Result<i64, CypherError> {
    match value {
        Value::Integer(i) => Ok(*i),
        other => Err(CypherError::TypeMismatch(format!(
            "range() expects integers, got {}",
            other.type_name()
        ))),
    }
}

/// The integers from `start` to `end`, both included, in steps of `step`.
///
/// `step` must not be 0. The sequence stops before an `i64` overflow.
fn range_values(start: i64, end: i64, step: i64) -> Vec<Value> {
    let mut out = Vec::new();
    let mut i = start;
    while (step > 0 && i <= end) || (step < 0 && i >= end) {
        out.push(Value::Integer(i));
        match i.checked_add(step) {
            Some(next) => i = next,
            None => break,
        }
    }

    out
}

/// `toBoolean(x)`: a boolean from a boolean, string or integer.
///
/// An unknown string gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument of any other type.
fn to_boolean(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    Ok(match &args[0] {
        Value::Boolean(b) => Value::Boolean(*b),
        Value::String(s) => match s.trim().to_ascii_lowercase().as_str() {
            "true" => Value::Boolean(true),
            "false" => Value::Boolean(false),
            _ => Value::Null,
        },
        Value::Integer(i) => Value::Boolean(*i != 0),
        Value::Null => Value::Null,
        v => return Err(type_error("toBoolean", v)),
    })
}

/// `toInteger(x)`: an integer from a number, boolean or string.
///
/// A float truncates. An unknown string gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument of any other type, or for a
/// string with a finite number out of the `i64` range.
fn to_integer(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    Ok(match &args[0] {
        Value::Integer(i) => Value::Integer(*i),
        #[expect(
            clippy::cast_possible_truncation,
            reason = "Neo4j truncates like a Java cast: NaN gives 0 and values out of range saturate, as `as` does"
        )]
        Value::Float(x) => Value::Integer(*x as i64),
        Value::Boolean(b) => Value::Integer(i64::from(*b)),
        Value::String(s) => string_to_integer(s)?,
        Value::Null => Value::Null,
        v => return Err(type_error("toInteger", v)),
    })
}

/// Parses the string argument of `toInteger`.
///
/// An integer string gives that integer. A float string truncates. Any other
/// string, and a string with an infinite or NaN number, gives `null`.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a finite number out of the `i64` range,
/// as Neo4j reports it.
fn string_to_integer(s: &str) -> Result<Value, CypherError> {
    // Unlike `toFloat`, Neo4j does not trim the string first, so
    // `toInteger(' 42')` is `null`.
    Ok(match (s.parse::<i64>(), parse_float(s)) {
        (Ok(i), _) => Value::Integer(i),
        (Err(_), None) => Value::Null,
        (Err(_), Some(x)) if !x.is_finite() => Value::Null,
        // Neo4j reports a finite number that does not fit an integer.
        (Err(_), Some(x)) => match to_i64(x) {
            Some(i) => Value::Integer(i),
            None => {
                return Err(CypherError::TypeMismatch(format!(
                    "integer, {s}, is too large"
                )));
            }
        },
    })
}

/// `toFloat(x)`: a float from a number or string.
///
/// An unknown string gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument of any other type.
fn to_float(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    Ok(match &args[0] {
        Value::Integer(i) => Value::Float(float_from_int(*i)),
        Value::Float(x) => Value::Float(*x),
        Value::String(s) => parse_float(s.trim()).map_or(Value::Null, Value::Float),
        Value::Null => Value::Null,
        v => return Err(type_error("toFloat", v)),
    })
}

/// `toString(x)`: the string form of a string, number or boolean.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument of any other type.
fn to_cypher_string(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    Ok(match &args[0] {
        Value::String(s) => Value::String(s.clone()),
        Value::Integer(i) => Value::String(i.to_string()),
        Value::Float(x) => Value::String(format_float(*x)),
        Value::Boolean(b) => Value::String(b.to_string()),
        Value::Null => Value::Null,
        v => return Err(type_error("toString", v)),
    })
}

/// The `…OrNull` conversions: the plain conversion, but `null` for a value of
/// a type it cannot convert.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and any
/// error of the plain conversion other than [`CypherError::TypeMismatch`].
fn to_or_null(f: Scalar, args: Vec<Value>) -> Result<Value, CypherError> {
    arity(f.name(), &args, 1)?;
    let value = args.into_iter().next().unwrap_or_default();
    convert_or_null(conversion(f), value)
}

/// The `…List` conversions: each element of a list through the `…OrNull` conversion.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1,
/// [`CypherError::TypeMismatch`] for an argument that is not a list, and any
/// error of the conversion other than [`CypherError::TypeMismatch`].
fn to_list(f: Scalar, args: Vec<Value>) -> Result<Value, CypherError> {
    let name = f.name();
    arity(name, &args, 1)?;
    match args.into_iter().next().unwrap_or_default() {
        Value::Null => Ok(Value::Null),
        Value::List(items) => Ok(Value::List(
            items
                .into_iter()
                .map(|v| convert_or_null(conversion(f), v))
                .collect::<Result<_, _>>()?,
        )),
        v => Err(type_error(name, &v)),
    }
}

/// `substring(s, start[, length])`: a part of the string, in characters from index 0.
///
/// A `null` argument gives `null`. A start or length past the end stops at the
/// end of the string.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for fewer than 2 or more than 3 arguments,
/// [`CypherError::TypeMismatch`] for an argument of the wrong type, and
/// [`CypherError::RuntimeError`] for a negative start or length on a
/// non-empty string.
fn substring(args: &[Value]) -> Result<Value, CypherError> {
    if !(2..=3).contains(&args.len()) {
        return Err(CypherError::InvalidQuery(
            "substring() expects 2 or 3 arguments".into(),
        ));
    }

    if args.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }

    let s = match &args[0] {
        Value::String(s) => s,
        v => return Err(type_error("substring", v)),
    };
    // Neo4j checks the indices only for a non-empty string.
    if s.is_empty() {
        return Ok(Value::String(String::new()));
    }

    let start = int_arg("substring", &args[1])?.unwrap_or(0);
    let len = args
        .get(2)
        .map(|v| int_arg("substring", v))
        .transpose()?
        .flatten();
    if start < 0 || len.is_some_and(|l| l < 0) {
        return Err(CypherError::RuntimeError(
            "substring() expects non-negative start and length".into(),
        ));
    }

    // Saturates: a start or length beyond usize::MAX passes the end
    // of any string.
    let saturate = |n: i64| usize::try_from(n).unwrap_or(usize::MAX);
    let chars = s.chars().skip(saturate(start));
    Ok(Value::String(match len {
        Some(l) => chars.take(saturate(l)).collect(),
        None => chars.collect(),
    }))
}

/// `left(s, n)` and `right(s, n)`: the first or the last `n` characters of the string.
///
/// A `null` argument gives `null`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 2,
/// [`CypherError::TypeMismatch`] for an argument of the wrong type, and
/// [`CypherError::RuntimeError`] for a negative length (for `left`, only on a
/// non-empty string).
fn left_or_right(f: Scalar, args: &[Value]) -> Result<Value, CypherError> {
    let name = f.name();
    arity(name, args, 2)?;
    if args.iter().any(Value::is_null) {
        return Ok(Value::Null);
    }

    let s = match &args[0] {
        Value::String(s) => s,
        v => return Err(type_error(name, v)),
    };
    // Neo4j checks the length of `left` only for a non-empty string.
    if f == Scalar::Left && s.is_empty() {
        return Ok(Value::String(String::new()));
    }

    // Not `null`: checked above.
    let n = int_arg(name, &args[1])?.unwrap_or_default();
    let Ok(n) = usize::try_from(n) else {
        return Err(CypherError::RuntimeError(format!(
            "{name}() expects a non-negative length"
        )));
    };

    let count = s.chars().count();
    Ok(Value::String(if f == Scalar::Left {
        s.chars().take(n).collect()
    } else {
        s.chars().skip(count.saturating_sub(n)).collect()
    }))
}

/// `replace(s, from, to)`: the string with every `from` replaced by `to`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 3, and
/// [`CypherError::TypeMismatch`] for a non-null argument that is not a string.
fn replace(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 3)?;
    match (&args[0], &args[1], &args[2]) {
        (Value::String(s), Value::String(from), Value::String(to)) => {
            Ok(Value::String(s.replace(from.as_str(), to)))
        }
        (a, b, c) if a.is_null() || b.is_null() || c.is_null() => Ok(Value::Null),
        (v, _, _) => Err(type_error("replace", v)),
    }
}

/// `split(s, delimiter)`: the parts of the string between the delimiters, as a list.
///
/// The delimiter is a string or a list of strings. See [`split_any`].
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 2, and
/// [`CypherError::TypeMismatch`] for an argument of the wrong type.
fn split(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 2)?;
    match (&args[0], &args[1]) {
        (Value::String(s), Value::String(sep)) => Ok(Value::List(split_any(s, &[sep]))),
        (a, b) if a.is_null() || b.is_null() => Ok(Value::Null),
        (Value::String(s), Value::List(seps)) => split_by_list(s, seps),
        (v, _) => Err(type_error("split", v)),
    }
}

/// `split(s, delimiters)` for a list of delimiters.
///
/// A `null` delimiter gives `null`.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a delimiter that is not a string.
fn split_by_list(s: &str, seps: &[Value]) -> Result<Value, CypherError> {
    let mut delimiters = Vec::with_capacity(seps.len());
    for sep in seps {
        match sep {
            Value::String(d) => delimiters.push(d.as_str()),
            Value::Null => return Ok(Value::Null),
            v => return Err(type_error("split", v)),
        }
    }

    Ok(Value::List(split_any(s, &delimiters)))
}

/// `abs(x)`: the absolute value of a number.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1,
/// [`CypherError::RuntimeError`] for `abs` of `i64::MIN`, and
/// [`CypherError::TypeMismatch`] for an argument that is not a number.
fn abs(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::Integer(i) => i
            .checked_abs()
            .map(Value::Integer)
            .ok_or_else(|| CypherError::RuntimeError("integer overflow".into())),
        Value::Float(x) => Ok(Value::Float(x.abs())),
        v => Err(type_error("abs", v)),
    }
}

/// `sign(x)`: the sign of a number as `-1`, `0` or `1`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a number.
fn sign(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::Integer(i) => Ok(Value::Integer(i.signum())),
        // Neo4j gives 0 for NaN as for zero.
        Value::Float(x) if *x == 0.0 || x.is_nan() => Ok(Value::Integer(0)),
        Value::Float(x) => Ok(Value::Integer(if *x > 0.0 { 1 } else { -1 })),
        v => Err(type_error("sign", v)),
    }
}

/// `atan2(y, x)`: the arctangent of `y / x` in radians.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 2, and
/// [`CypherError::TypeMismatch`] for a non-null argument that is not a number.
fn atan2(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 2)?;
    match (args[0].as_f64(), args[1].as_f64()) {
        (Some(y), Some(x)) => Ok(Value::Float(y.atan2(x))),
        _ if args[0].is_null() || args[1].is_null() => Ok(Value::Null),
        (y, _) => {
            let wrong = if y.is_none() { &args[0] } else { &args[1] };
            Err(type_error(name, wrong))
        }
    }
}

/// `isEmpty(x)`: whether a list, map or string is empty.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument of any other type.
fn is_empty(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::List(l) => Ok(Value::Boolean(l.is_empty())),
        Value::Map(m) => Ok(Value::Boolean(m.is_empty())),
        Value::String(s) => Ok(Value::Boolean(s.is_empty())),
        v => Err(type_error(name, v)),
    }
}

/// `isNaN(x)`: whether a number is NaN. Always `false` for an integer.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a number.
fn is_nan(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::Integer(_) => Ok(Value::Boolean(false)),
        Value::Float(x) => Ok(Value::Boolean(x.is_nan())),
        v => Err(type_error(name, v)),
    }
}

/// `char_length(s)`: the number of characters of a string.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a string.
fn char_length(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::String(s) => Ok(Value::Integer(int_from_len(s.chars().count()))),
        v => Err(type_error(name, v)),
    }
}

/// `elementId(x)`: a string ID of a node or relationship, e.g. `node:3`.
///
/// Derived from the index, so like `id()` it changes when a `DELETE` on a
/// `petgraph::Graph` moves another element into a freed slot.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 1, and
/// [`CypherError::TypeMismatch`] for an argument that is not a node or a relationship.
fn element_id(name: &str, args: &[Value]) -> Result<Value, CypherError> {
    arity(name, args, 1)?;
    match &args[0] {
        Value::Null => Ok(Value::Null),
        Value::Node(n) => Ok(Value::String(format!("node:{}", n.index()))),
        Value::Relationship(e) => Ok(Value::String(format!("relationship:{}", e.index()))),
        v => Err(type_error(name, v)),
    }
}

/// `nullIf(a, b)`: `null` when `a` equals `b`, else `a`.
///
/// # Errors
///
/// [`CypherError::InvalidQuery`] for an argument count other than 2.
fn null_if(name: &str, args: Vec<Value>) -> Result<Value, CypherError> {
    arity(name, &args, 2)?;
    let mut args = args.into_iter();
    let (a, b) = (
        args.next().unwrap_or_default(),
        args.next().unwrap_or_default(),
    );

    Ok(if a.equivalent(&b) { Value::Null } else { a })
}

/// 64 random bits. Not cryptographic: every `RandomState` gets fresh `SipHash`
/// keys, so hashing nothing yields new random bits.
fn random_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher, RandomState};
    RandomState::new().build_hasher().finish()
}

/// A uniform float in `[0, 1)`.
fn rand() -> Value {
    /// 2^53, the number of distinct 53-bit values.
    const SCALE: f64 = 9_007_199_254_740_992.0;
    #[expect(
        clippy::cast_precision_loss,
        reason = "a 53-bit integer is exact in f64"
    )]
    let bits = (random_u64() >> 11) as f64;
    Value::Float(bits / SCALE)
}

/// A random (version 4) UUID, lowercase and hyphenated. Random enough to be
/// unique, but not from a cryptographic generator: do not use it as a
/// secret or an unguessable token.
fn random_uuid() -> String {
    let mut bits = (u128::from(random_u64()) << 64) | u128::from(random_u64());
    bits = (bits & !(0xF << 76)) | (0x4 << 76); // version 4
    bits = (bits & !(0x3 << 62)) | (0x2 << 62); // RFC 4122 variant
    let hex = format!("{bits:032x}");
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

/// The running state of one aggregate over one group.
pub(crate) struct Accumulator {
    /// The aggregate to compute.
    function: Aggregate,
    /// Whether `DISTINCT` applies, so each value counts only once.
    distinct: bool,
    /// The accepted non-null values, in input order. Stays empty for [`Aggregate::Count`].
    values: Vec<Value>,
    /// The values seen so far, for `DISTINCT`.
    seen: BTreeSet<Ordered>,
    /// The number of accepted values, or of rows for `count(*)`.
    count: i64,
    /// The second argument of `percentileCont` / `percentileDisc`.
    percentile: Option<Value>,
}

impl Accumulator {
    /// Starts an empty accumulator for `function`.
    pub(crate) fn new(function: Aggregate, distinct: bool) -> Self {
        Self {
            function,
            distinct,
            values: Vec::new(),
            seen: BTreeSet::new(),
            count: 0,
            percentile: None,
        }
    }

    /// Adds one row. `None` is `count(*)`, which counts every row.
    pub(crate) fn add(&mut self, args: Option<Vec<Value>>) {
        let Some(mut args) = args else {
            self.count += 1;
            return;
        };
        if self.function.is_percentile() && args.len() > 1 {
            self.percentile = Some(args.swap_remove(1));
        }
        let Some(value) = args.into_iter().next() else {
            return;
        };
        if value.is_null() {
            return;
        }
        if self.distinct && !self.seen.insert(Ordered(vec![value.clone()])) {
            return;
        }
        self.count += 1;
        if self.function != Aggregate::Count {
            self.values.push(value);
        }
    }

    /// Computes the result of the aggregate over all added rows.
    ///
    /// # Errors
    ///
    /// [`CypherError::TypeMismatch`] for a non-numeric value in a numeric aggregate.
    /// [`CypherError::RuntimeError`] for an integer overflow in `sum`, or for a percentile
    /// outside `0.0..=1.0`.
    pub(crate) fn finish(self) -> Result<Value, CypherError> {
        use Aggregate as A;
        Ok(match self.function {
            A::Count => Value::Integer(self.count),
            A::Collect => Value::List(self.values),
            A::Min => self
                .values
                .into_iter()
                .min_by(Value::order)
                .unwrap_or_default(),
            A::Max => self
                .values
                .into_iter()
                .max_by(Value::order)
                .unwrap_or_default(),
            A::Sum => sum(&self.values)?,
            A::Avg => avg(&self.values)?,
            A::StDev | A::StDevP | A::Var | A::VarP => deviation(self.function, &self.values)?,
            A::PercentileCont | A::PercentileDisc => {
                percentile(self.function, self.values, self.percentile.as_ref())?
            }
        })
    }
}

/// The values of a numeric aggregate `name` as floats.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a value that is not a number.
fn numbers(name: &str, values: &[Value]) -> Result<Vec<f64>, CypherError> {
    values
        .iter()
        .map(|v| v.as_f64().ok_or_else(|| type_error(name, v)))
        .collect()
}

/// `sum(x)`: an integer for integer input, else a float. `0` for no values.
///
/// # Errors
///
/// [`CypherError::RuntimeError`] for an integer overflow, and
/// [`CypherError::TypeMismatch`] for a value that is not a number.
fn sum(values: &[Value]) -> Result<Value, CypherError> {
    if !values.iter().all(|v| matches!(v, Value::Integer(_))) {
        return Ok(Value::Float(numbers("sum", values)?.iter().sum()));
    }

    let mut sum: i64 = 0;
    for v in values {
        if let Value::Integer(i) = v {
            sum = sum
                .checked_add(*i)
                .ok_or_else(|| CypherError::RuntimeError("integer overflow".into()))?;
        }
    }

    Ok(Value::Integer(sum))
}

/// `avg(x)`: the arithmetic mean as a float. `null` for no values.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a value that is not a number.
fn avg(values: &[Value]) -> Result<Value, CypherError> {
    let xs = numbers("avg", values)?;
    if xs.is_empty() {
        return Ok(Value::Null);
    }

    Ok(Value::Float(
        xs.iter().sum::<f64>() / float_from_len(xs.len()),
    ))
}

/// `stDev`, `stDevP`, `var` and `varP`: the sample or population standard
/// deviation or variance. `null` for no values.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a value that is not a number.
fn deviation(function: Aggregate, values: &[Value]) -> Result<Value, CypherError> {
    use Aggregate as A;
    let xs = numbers(function.name(), values)?;
    if xs.is_empty() {
        return Ok(Value::Null);
    }

    let n = float_from_len(xs.len());
    // Sample statistics divide by n - 1, population ones by n.
    let denominator = if matches!(function, A::StDev | A::Var) {
        n - 1.0
    } else {
        n
    };
    let var = if denominator <= 0.0 {
        0.0
    } else {
        let mean = xs.iter().sum::<f64>() / n;
        xs.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / denominator
    };

    Ok(Value::Float(if matches!(function, A::Var | A::VarP) {
        var
    } else {
        var.sqrt()
    }))
}

/// `percentileCont` and `percentileDisc`: the percentile `p` of the values.
///
/// No percentile, or no values, gives `null`.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a percentile or a value that is not a
/// number, and [`CypherError::RuntimeError`] for a percentile outside `0.0..=1.0`.
fn percentile(
    function: Aggregate,
    values: Vec<Value>,
    percentile: Option<&Value>,
) -> Result<Value, CypherError> {
    let p = match percentile {
        Some(v) => v.as_f64().ok_or_else(|| type_error("percentile", v))?,
        None => return Ok(Value::Null),
    };
    if !(0.0..=1.0).contains(&p) {
        return Err(CypherError::RuntimeError(
            "percentile must be between 0.0 and 1.0".into(),
        ));
    }

    if values.is_empty() {
        return Ok(Value::Null);
    }

    if function == Aggregate::PercentileDisc {
        percentile_disc(values, p)
    } else {
        percentile_cont(values, p)
    }
}

/// `percentileDisc`: the input value at the percentile `p`, with `p` in
/// `0.0..=1.0` and at least one value.
///
/// Returns one of the inputs, so no float round trip.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a value that is not a number.
fn percentile_disc(mut values: Vec<Value>, p: f64) -> Result<Value, CypherError> {
    if let Some(v) = values.iter().find(|v| v.as_f64().is_none()) {
        return Err(type_error("percentile", v));
    }

    values.sort_by(Value::order);
    let idx = rank_index((p * float_from_len(values.len())).ceil()).saturating_sub(1);

    Ok(values.swap_remove(idx.min(values.len() - 1)))
}

/// `percentileCont`: the percentile `p`, interpolated linearly between the two
/// nearest values, with `p` in `0.0..=1.0` and at least one value.
///
/// # Errors
///
/// [`CypherError::TypeMismatch`] for a value that is not a number.
fn percentile_cont(mut values: Vec<Value>, p: f64) -> Result<Value, CypherError> {
    let mut xs = numbers("percentile", &values)?;
    xs.sort_by(f64::total_cmp);
    let rank = p * float_from_len(xs.len() - 1);
    let (lo, hi) = (rank_index(rank.floor()), rank_index(rank.ceil()));
    if lo == hi {
        // An exact rank returns that input as it is, an integer
        // staying an integer, as Neo4j does.
        values.sort_by(Value::order);
        return Ok(values.swap_remove(lo));
    }

    Ok(Value::Float(
        xs[lo] + (xs[hi] - xs[lo]) * (rank - float_from_len(lo)),
    ))
}

/// Converts a whole, non-negative percentile rank to an index.
///
/// `rank` is `p * len` or `p * (len - 1)` rounded, with `p` in `0.0..=1.0`, so
/// it lies in `0..=len`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "rank is whole and in 0..=len, below 2^53, checked by the range of p, so the cast is exact"
)]
fn rank_index(rank: f64) -> usize {
    rank as usize
}

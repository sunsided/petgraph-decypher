//! Expression evaluation directly over the HIR expression arena.

use std::cmp::Ordering;
use std::rc::Rc;

use decypher::ast::expr::NormalForm;
use decypher::hir::arena::{LabelId, PropertyKeyId};
use decypher::hir::expr::{
    BinaryOp, CaseExpr, CollectionQuantifier, ComparisonOperator, InterpolatedPart,
    ListComprehension, Literal, MapProjectionItem, PatternComprehension, UnaryOp,
};
use decypher::hir::{BindingId, ExprId, ExprKind, GraphPattern, LabelExpr};

use super::functions::{self, Function, Scalar};
use super::{Access, Executor, Result, Row, bound, type_predicate};
use crate::element::{CypherEdge, CypherNode};
use crate::error::CypherError;
use crate::graph::CypherGraph;
use crate::value::{Properties, Value, format_float, int_from_len};

/// The [`CypherError::TypeMismatch`] for an operator or function (`what`)
/// that gets a value of the wrong type.
fn type_error(what: &str, value: &Value) -> CypherError {
    CypherError::TypeMismatch(format!("{what} does not accept {}", value.type_name()))
}

/// The error for integer arithmetic that leaves the `i64` range.
fn overflow() -> CypherError {
    CypherError::RuntimeError("integer overflow".into())
}

/// Three-valued logic: `Some(bool)` or `None` for `null`.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] when `value` is not a boolean or
/// `null`. `what` names the operator in the message.
fn truth(value: &Value, what: &str) -> Result<Option<bool>> {
    match value {
        Value::Boolean(b) => Ok(Some(*b)),
        Value::Null => Ok(None),
        other => Err(type_error(what, other)),
    }
}

/// The inverse of [`truth`]: `None` becomes `null`.
fn from_truth(t: Option<bool>) -> Value {
    t.map_or(Value::Null, Value::Boolean)
}

/// `<`, `<=`, `>`, `>=`, `=`, `<>` with Cypher's `null` semantics.
///
/// A `null` operand gives `null`. Values that cannot be ordered against each
/// other also give `null`. An ordering with `NaN` and a number is `false`.
/// The string operators give `null` unless both operands are strings.
///
/// `=~` goes to [`Executor::regex_match`] and gives `null` here.
fn compare(op: ComparisonOperator, a: &Value, b: &Value) -> Value {
    use ComparisonOperator as C;
    match op {
        C::Eq => from_truth(a.cypher_eq(b)),
        C::Ne => from_truth(a.cypher_eq(b).map(|e| !e)),
        C::Lt | C::Le | C::Gt | C::Ge => {
            if a.is_null() || b.is_null() {
                return Value::Null;
            }
            let nan = |v: &Value| matches!(v, Value::Float(f) if f.is_nan());
            if (nan(a) || nan(b)) && a.as_f64().is_some() && b.as_f64().is_some() {
                return Value::Boolean(false);
            }
            match a.cypher_cmp(b) {
                None => Value::Null,
                Some(o) => Value::Boolean(match op {
                    C::Lt => o == Ordering::Less,
                    C::Le => o != Ordering::Greater,
                    C::Gt => o == Ordering::Greater,
                    _ => o != Ordering::Less,
                }),
            }
        }
        C::StartsWith | C::EndsWith | C::Contains => match (a, b) {
            (Value::String(s), Value::String(t)) => Value::Boolean(match op {
                C::StartsWith => s.starts_with(t.as_str()),
                C::EndsWith => s.ends_with(t.as_str()),
                _ => s.contains(t.as_str()),
            }),
            _ => Value::Null,
        },
        C::RegexMatch => Value::Null,
    }
}

/// `a || b`: concatenates two strings or two lists.
///
/// Like Neo4j at runtime, the types are checked first: an operand that is
/// not a string, a list or `null` is an error even when the other one is
/// `null`. Otherwise a `null` operand gives `null`.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] for an operand that is not a
/// string, a list or `null`, and for a string with a list.
fn concat(a: Value, b: Value) -> Result<Value> {
    for v in [&a, &b] {
        if !matches!(v, Value::Null | Value::String(_) | Value::List(_)) {
            return Err(type_error("||", v));
        }
    }

    match (a, b) {
        (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
        (Value::String(x), Value::String(y)) => Ok(Value::String(x + &y)),
        (Value::List(mut x), Value::List(y)) => {
            x.extend(y);
            Ok(Value::List(x))
        }
        (_, other) => Err(type_error("||", &other)),
    }
}

/// `form` of `IS [form] NORMALIZED`, or `None` for `null` and for a value
/// that is not a string.
fn is_normalized(value: &Value, form: Option<NormalForm>) -> Option<bool> {
    let Value::String(s) = value else {
        return None;
    };

    Some(match form.unwrap_or(NormalForm::Nfc) {
        NormalForm::Nfc => unicode_normalization::is_nfc(s),
        NormalForm::Nfd => unicode_normalization::is_nfd(s),
        NormalForm::Nfkc => unicode_normalization::is_nfkc(s),
        NormalForm::Nfkd => unicode_normalization::is_nfkd(s),
    })
}

/// The text of one `{expr}` part of an interpolated string, as `toString`
/// gives it. `None` for `null`, which makes the whole string `null`.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] for a value that `toString` does
/// not convert, such as a list or a map.
fn interpolated_text(value: Value) -> Result<Option<String>> {
    match value {
        Value::Null => Ok(None),
        Value::String(s) => Ok(Some(s)),
        v @ (Value::Integer(_) | Value::Float(_) | Value::Boolean(_)) => {
            match functions::call(Scalar::ToString, vec![v])? {
                Value::String(s) => Ok(Some(s)),
                _ => Ok(None),
            }
        }
        other => Err(type_error("interpolated string", &other)),
    }
}

/// The comparison operator of a binary operator; `None` for the other
/// operators.
fn comparison_op(op: BinaryOp) -> Option<ComparisonOperator> {
    use ComparisonOperator as C;
    Some(match op {
        BinaryOp::Eq => C::Eq,
        BinaryOp::Ne => C::Ne,
        BinaryOp::Lt => C::Lt,
        BinaryOp::Le => C::Le,
        BinaryOp::Gt => C::Gt,
        BinaryOp::Ge => C::Ge,
        BinaryOp::RegexMatch => C::RegexMatch,
        BinaryOp::StartsWith => C::StartsWith,
        BinaryOp::EndsWith => C::EndsWith,
        BinaryOp::Contains => C::Contains,
        _ => return None,
    })
}

/// `+`, `-`, `*`, `/`, `%` and `^` with Cypher's `null` semantics: a
/// `null` operand gives `null`.
///
/// Two integers give an integer; any float operand gives a float. `+` also
/// concatenates lists, adds an item to a list, and concatenates a string with
/// a string, number or boolean.
///
/// # Errors
///
/// Returns [`CypherError::DivisionByZero`] for an integer `/` or `%` by 0.
/// Returns [`CypherError::RuntimeError`] when integer arithmetic overflows.
/// Returns [`CypherError::TypeMismatch`] for operands that are not numbers
/// and that `+` cannot concatenate. Returns [`CypherError::Unsupported`] for
/// other operators.
fn arithmetic(op: BinaryOp, a: Value, b: Value) -> Result<Value> {
    use Value as V;
    if a.is_null() || b.is_null() {
        return Ok(V::Null);
    }
    match op {
        BinaryOp::Add => match (a, b) {
            (V::Integer(x), V::Integer(y)) => x.checked_add(y).map(V::Integer).ok_or_else(overflow),
            (V::List(mut x), V::List(y)) => {
                x.extend(y);
                Ok(V::List(x))
            }
            (V::List(mut x), y) => {
                x.push(y);
                Ok(V::List(x))
            }
            (x, V::List(mut y)) => {
                y.insert(0, x);
                Ok(V::List(y))
            }
            (V::String(x), y) => Ok(V::String(x + &concat_part(&y)?)),
            (x, V::String(y)) => Ok(V::String(concat_part(&x)? + &y)),
            (x, y) => float_op(&x, &y, "+", |p, q| p + q),
        },
        BinaryOp::Subtract => match (&a, &b) {
            (V::Integer(x), V::Integer(y)) => {
                x.checked_sub(*y).map(V::Integer).ok_or_else(overflow)
            }
            _ => float_op(&a, &b, "-", |p, q| p - q),
        },
        BinaryOp::Multiply => match (&a, &b) {
            (V::Integer(x), V::Integer(y)) => {
                x.checked_mul(*y).map(V::Integer).ok_or_else(overflow)
            }
            _ => float_op(&a, &b, "*", |p, q| p * q),
        },
        BinaryOp::Divide => match (&a, &b) {
            (V::Integer(_), V::Integer(0)) => Err(CypherError::DivisionByZero),
            (V::Integer(x), V::Integer(y)) => {
                x.checked_div(*y).map(V::Integer).ok_or_else(overflow)
            }
            _ => float_op(&a, &b, "/", |p, q| p / q),
        },
        BinaryOp::Modulo => match (&a, &b) {
            (V::Integer(_), V::Integer(0)) => Err(CypherError::DivisionByZero),
            (V::Integer(x), V::Integer(y)) => {
                x.checked_rem(*y).map(V::Integer).ok_or_else(overflow)
            }
            _ => float_op(&a, &b, "%", |p, q| p % q),
        },
        // `^` always yields a float.
        BinaryOp::Power => float_op(&a, &b, "^", f64::powf),
        other => Err(CypherError::Unsupported(format!("operator {other:?}"))),
    }
}

/// The text of a value that `+` concatenates to a string.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] for a value that is not a string,
/// number or boolean.
fn concat_part(v: &Value) -> Result<String> {
    match v {
        Value::String(s) => Ok(s.clone()),
        Value::Integer(i) => Ok(i.to_string()),
        Value::Float(f) => Ok(format_float(*f)),
        Value::Boolean(b) => Ok(b.to_string()),
        other => Err(type_error("+", other)),
    }
}

/// Applies `apply` to two numbers as floats. `op` names the operator in the
/// error message.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] when an operand is not a number.
fn float_op(lhs: &Value, rhs: &Value, op: &str, apply: impl Fn(f64, f64) -> f64) -> Result<Value> {
    match (lhs.as_f64(), rhs.as_f64()) {
        (Some(left), Some(right)) => Ok(Value::Float(apply(left, right))),
        (None, _) => Err(type_error(op, lhs)),
        _ => Err(type_error(op, rhs)),
    }
}

/// A list index, counting from the end when negative.
fn list_index(len: usize, i: i64) -> Option<usize> {
    let from_start = if i < 0 { int_from_len(len) + i } else { i };
    usize::try_from(from_start).ok().filter(|&i| i < len)
}

/// The parts of `reduce` and `allReduce`.
struct Fold {
    /// The accumulator variable.
    accumulator: BindingId,
    /// The initial value of the accumulator.
    init: ExprId,
    /// The variable bound to each item of the list.
    variable: BindingId,
    /// The list to fold.
    list: ExprId,
    /// The next accumulator value, from the accumulator and the item.
    expression: ExprId,
}

/// The parts of a map comprehension. See [`Executor::map_comprehension`].
struct MapComprehension {
    /// The variable bound to each key of a map source; `None` for a list
    /// source.
    key_variable: Option<BindingId>,
    /// The variable bound to each list item or map value.
    variable: BindingId,
    /// The list or map to walk.
    source: ExprId,
    /// The optional `WHERE` filter.
    filter: Option<ExprId>,
    /// The key of each result entry. Must be a string.
    key: ExprId,
    /// The value of each result entry.
    value: ExprId,
}

/// The value of a literal.
fn literal(lit: &Literal) -> Value {
    match lit {
        Literal::Null => Value::Null,
        Literal::Boolean(b) => Value::Boolean(*b),
        Literal::Integer(i) => Value::Integer(*i),
        Literal::Float(f) => Value::Float(*f),
        Literal::String(s) => Value::String(s.clone()),
    }
}

/// The [`CypherError::Unsupported`] for an expression that this crate does
/// not run.
///
/// Only call this for the kinds that [`Executor::eval`] rejects. Other kinds
/// get a generic message.
fn unsupported(expr: &ExprKind) -> CypherError {
    CypherError::Unsupported(
        match expr {
            ExprKind::ExistsSubquery(_)
            | ExprKind::CountSubquery(_)
            | ExprKind::CollectSubquery(_) => "EXISTS / COUNT / COLLECT subqueries",
            ExprKind::Chronological { .. } => "chronological comparisons (IS BEFORE, IS AFTER, …)",
            _ => "this expression",
        }
        .into(),
    )
}

/// The result of `all`, `any`, `none` or `single` from the counts of
/// `true`, `null` and `false` predicate results.
fn quantify(
    quantifier: CollectionQuantifier,
    trues: usize,
    nulls: usize,
    falses: usize,
) -> Option<bool> {
    match quantifier {
        CollectionQuantifier::All if falses > 0 => Some(false),
        CollectionQuantifier::None if trues > 0 => Some(false),
        CollectionQuantifier::All | CollectionQuantifier::None => (nulls == 0).then_some(true),
        CollectionQuantifier::Any if trues > 0 => Some(true),
        CollectionQuantifier::Any => (nulls == 0).then_some(false),
        CollectionQuantifier::Single if trues > 1 => Some(false),
        CollectionQuantifier::Single if nulls > 0 => None,
        CollectionQuantifier::Single => Some(trues == 1),
    }
}

/// `AND`, `OR` and `XOR` in three-valued logic. `None` is `null`.
fn logic(op: BinaryOp, a: Option<bool>, b: Option<bool>) -> Option<bool> {
    match (op, a, b) {
        (BinaryOp::And, Some(false), _)
        | (BinaryOp::And, _, Some(false))
        | (BinaryOp::Or, Some(false), Some(false)) => Some(false),
        (BinaryOp::And, Some(true), Some(true))
        | (BinaryOp::Or, Some(true), _)
        | (BinaryOp::Or, _, Some(true)) => Some(true),
        (BinaryOp::Xor, Some(x), Some(y)) => Some(x != y),
        _ => None,
    }
}

/// `needle IN list`.
///
/// A `null` list gives `null`. Without a match, a `null` comparison with
/// an item gives `null`.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] when `list` is not a list.
fn contains(needle: &Value, list: Value) -> Result<Value> {
    let items = match list {
        Value::Null => return Ok(Value::Null),
        Value::List(items) => items,
        other => return Err(type_error("IN", &other)),
    };
    let mut unknown = false;
    for item in &items {
        match needle.cypher_eq(item) {
            Some(true) => return Ok(Value::Boolean(true)),
            None => unknown = true,
            Some(false) => {}
        }
    }

    Ok(if unknown {
        Value::Null
    } else {
        Value::Boolean(false)
    })
}

impl<A: Access> Executor<'_, A> {
    /// Evaluates the expression `id` of the current unit on `row`.
    ///
    /// Most operators propagate `null`: a `null` operand gives `null`. Reads
    /// of an element that this query deleted fail. The row stays unchanged;
    /// scoped variables (comprehensions, `reduce`) bind in a copy.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::TypeMismatch`] for an operand of the wrong
    /// type, [`CypherError::RuntimeError`] for overflow or a read of a deleted
    /// element, [`CypherError::DivisionByZero`] for an integer division by 0,
    /// [`CypherError::InvalidQuery`] for an invalid `=~` pattern or `IS ::`
    /// type, and [`CypherError::Unsupported`] for expressions that this crate
    /// does not run (subqueries and chronological comparisons).
    pub(super) fn eval(&self, id: ExprId, row: &Row) -> Result<Value> {
        let q = self.q;
        let expr = &q.hir.arenas.expressions.get(id).kind;
        match expr {
            ExprKind::Literal(lit) => Ok(literal(lit)),
            ExprKind::Binding(b) => Ok(bound(row, *b)),
            ExprKind::Parameter(p) => Ok(self.param(*p).clone()),
            ExprKind::Property { base, key } => {
                let base = self.eval(*base, row)?;
                self.property(&base, &q.keys[key.0])
            }
            ExprKind::List(items) => self.eval_list(items, row),
            ExprKind::Map(entries) => self.eval_map(entries, row),
            ExprKind::Unary { op, expr } => self.unary(*op, *expr, row),
            ExprKind::Binary { op, left, right } => self.binary(*op, *left, *right, row),
            ExprKind::Comparison { left, operators } => self.comparison(*left, operators, row),
            ExprKind::In { lhs, rhs } => self.in_list(*lhs, *rhs, row),
            ExprKind::IsNull { operand, negated } => {
                let null = self.eval(*operand, row)?.is_null();
                Ok(Value::Boolean(null != *negated))
            }
            ExprKind::FunctionCall { function, args, .. } => {
                self.call(q.functions[function.0], args, row)
            }
            ExprKind::CountStar => Err(CypherError::InvalidQuery(
                "count(*) outside of an aggregation".into(),
            )),
            ExprKind::Case(case) => self.case(case, row),
            ExprKind::ListComprehension(lc) => self.list_comprehension(lc, row),
            ExprKind::PatternComprehension(pc) => self.pattern_comprehension(pc, row),
            ExprKind::PatternExpr(pattern) => self.pattern_exists(pattern, row),
            ExprKind::CollectionFilter {
                quantifier,
                variable,
                collection,
                predicate,
            } => self.collection_filter(*quantifier, *variable, *collection, *predicate, row),
            ExprKind::Reduce { .. } | ExprKind::MapComprehension { .. } => self.scoped(expr, row),
            ExprKind::NodeLabels { base, labels } => self.node_labels(*base, labels, row),
            ExprKind::LabelCheck { base, expression } => self.label_check(*base, expression, row),
            ExprKind::ListIndex { list, index } => self.index_access(*list, *index, row),
            ExprKind::ListSlice { list, start, end } => self.list_slice(*list, *start, *end, row),
            ExprKind::MapProjection { base, items } => self.map_projection(*base, items, row),
            ExprKind::IsNormalized { .. } | ExprKind::IsTyped { .. } => {
                self.is_predicate(expr, row)
            }
            ExprKind::InterpolatedString { parts } => self.interpolated_string(parts, row),
            ExprKind::ExistsSubquery(_)
            | ExprKind::CountSubquery(_)
            | ExprKind::CollectSubquery(_)
            | ExprKind::Chronological { .. } => Err(unsupported(expr)),
        }
    }

    /// `reduce`, `allReduce` and map comprehensions: the expressions that
    /// bind their own variables in a copy of `row`.
    fn scoped(&self, expr: &ExprKind, row: &Row) -> Result<Value> {
        match expr {
            ExprKind::Reduce {
                accumulator,
                init,
                variable,
                list,
                expression,
                predicate,
            } => {
                let fold = Fold {
                    accumulator: *accumulator,
                    init: *init,
                    variable: *variable,
                    list: *list,
                    expression: *expression,
                };
                match predicate {
                    None => self.reduce(&fold, row),
                    Some(p) => self.all_reduce(&fold, *p, row),
                }
            }
            ExprKind::MapComprehension {
                key_variable,
                variable,
                source,
                filter,
                key,
                value,
            } => self.map_comprehension(
                &MapComprehension {
                    key_variable: *key_variable,
                    variable: *variable,
                    source: *source,
                    filter: *filter,
                    key: *key,
                    value: *value,
                },
                row,
            ),
            _ => Err(unsupported(expr)),
        }
    }

    /// `x IS [NOT] [form] NORMALIZED` and `x IS [NOT] :: type`.
    ///
    /// `IS NORMALIZED` gives `null` for a value that is not a string.
    /// `IS ::` never gives `null`: `null` is a value of every nullable type.
    fn is_predicate(&self, expr: &ExprKind, row: &Row) -> Result<Value> {
        match expr {
            ExprKind::IsNormalized {
                operand,
                negated,
                form,
            } => {
                let normalized = is_normalized(&self.eval(*operand, row)?, *form);
                Ok(from_truth(normalized.map(|n| n != *negated)))
            }
            ExprKind::IsTyped {
                operand,
                negated,
                type_name,
            } => {
                let value = self.eval(*operand, row)?;
                let accepts = type_predicate::parse(type_name)?.accepts(&value);
                Ok(Value::Boolean(accepts != *negated))
            }
            _ => Err(unsupported(expr)),
        }
    }

    /// `needle IN list`: evaluates `needle`, then `list`, then
    /// [`contains`].
    fn in_list(&self, needle: ExprId, list: ExprId, row: &Row) -> Result<Value> {
        let needle = self.eval(needle, row)?;
        contains(&needle, self.eval(list, row)?)
    }

    /// A pattern used as a predicate: `true` when it has at least one
    /// match. The search stops after the first match.
    fn pattern_exists(&self, pattern: &GraphPattern, row: &Row) -> Result<Value> {
        Ok(Value::Boolean(
            !self.match_pattern(pattern, row, &[], Some(1))?.is_empty(),
        ))
    }

    /// Evaluates the `items` of a list literal from left to right.
    fn eval_list(&self, items: &[ExprId], row: &Row) -> Result<Value> {
        Ok(Value::List(
            items
                .iter()
                .map(|&e| self.eval(e, row))
                .collect::<Result<_>>()?,
        ))
    }

    /// Evaluates the `entries` of a map literal in source order.
    fn eval_map(&self, entries: &[(PropertyKeyId, ExprId)], row: &Row) -> Result<Value> {
        let q = self.q;
        Ok(Value::Map(
            entries
                .iter()
                .map(|(k, e)| Ok((q.keys[k.0].clone(), self.eval(*e, row)?)))
                .collect::<Result<_>>()?,
        ))
    }

    /// Evaluates a unary operator: `NOT`, unary `+` or unary `-`.
    ///
    /// A `null` operand gives `null`.
    fn unary(&self, op: UnaryOp, operand: ExprId, row: &Row) -> Result<Value> {
        let v = self.eval(operand, row)?;
        match (op, v) {
            (_, Value::Null) => Ok(Value::Null),
            (UnaryOp::Not, v) => Ok(from_truth(truth(&v, "NOT")?.map(|b| !b))),
            (UnaryOp::Plus, v @ (Value::Integer(_) | Value::Float(_))) => Ok(v),
            (UnaryOp::Negate, Value::Integer(i)) => {
                i.checked_neg().map(Value::Integer).ok_or_else(overflow)
            }
            (UnaryOp::Negate, Value::Float(f)) => Ok(Value::Float(-f)),
            (_, v) => Err(type_error("unary operator", &v)),
        }
    }

    /// `[variable IN collection WHERE filter | map]`.
    ///
    /// A `null` collection gives `null`. The variable binds in a copy of
    /// `row`. Without a `map`, the result keeps the items that pass the
    /// filter.
    fn list_comprehension(&self, lc: &ListComprehension, row: &Row) -> Result<Value> {
        let items = match self.eval(lc.collection, row)? {
            Value::Null => return Ok(Value::Null),
            Value::List(items) => items,
            other => return Err(type_error("list comprehension", &other)),
        };
        let mut inner = row.clone();
        let mut out = Vec::with_capacity(items.len());
        for item in items {
            inner[lc.variable.0] = Some(Rc::new(item));
            if let Some(filter) = lc.filter
                && !self.is_true(filter, &inner)?
            {
                continue;
            }

            out.push(match lc.map {
                Some(map) => self.eval(map, &inner)?,
                None => bound(&inner, lc.variable),
            });
        }

        Ok(Value::List(out))
    }

    /// `[pattern WHERE filter | map]`: the `map` of every match of the
    /// pattern that passes the filter.
    fn pattern_comprehension(&self, pc: &PatternComprehension, row: &Row) -> Result<Value> {
        let matches = self.match_path(&pc.pattern, pc.variable, row)?;
        let mut out = Vec::with_capacity(matches.len());
        for m in matches {
            if let Some(filter) = pc.filter
                && !self.is_true(filter, &m)?
            {
                continue;
            }

            out.push(self.eval(pc.map, &m)?);
        }

        Ok(Value::List(out))
    }

    /// `all`, `any`, `none` and `single` over a list.
    ///
    /// A `null` collection gives `null`. The predicate is evaluated for
    /// every item, with `variable` bound in a copy of `row`. Without a
    /// predicate, every item counts as `true`.
    fn collection_filter(
        &self,
        quantifier: CollectionQuantifier,
        variable: BindingId,
        collection: ExprId,
        predicate: Option<ExprId>,
        row: &Row,
    ) -> Result<Value> {
        let items = match self.eval(collection, row)? {
            Value::Null => return Ok(Value::Null),
            Value::List(items) => items,
            other => return Err(type_error("list predicate", &other)),
        };
        let mut inner = row.clone();
        let (mut trues, mut nulls) = (0usize, 0usize);
        let total = items.len();
        for item in items {
            inner[variable.0] = Some(Rc::new(item));
            let t = match predicate {
                Some(p) => truth(&self.eval(p, &inner)?, "list predicate")?,
                None => Some(true),
            };
            match t {
                Some(true) => trues += 1,
                None => nulls += 1,
                Some(false) => {}
            }
        }

        let falses = total - trues - nulls;
        Ok(from_truth(quantify(quantifier, trues, nulls, falses)))
    }

    /// `reduce(accumulator = init, variable IN list | expression)`.
    ///
    /// A `null` list gives `null`. The accumulator and the variable bind in
    /// a copy of `row`; `init` is evaluated on `row` itself.
    fn reduce(&self, fold: &Fold, row: &Row) -> Result<Value> {
        let Some(items) = self.fold_items(fold, row)? else {
            return Ok(Value::Null);
        };
        let mut inner = row.clone();
        inner[fold.accumulator.0] = Some(Rc::new(self.eval(fold.init, row)?));
        for item in items {
            self.fold_step(fold, item, &mut inner)?;
        }

        Ok(bound(&inner, fold.accumulator))
    }

    /// `allReduce(accumulator = init, variable IN list | expression,
    /// predicate)`: whether `predicate` holds for the accumulator after
    /// each step. The initial value is not tested.
    ///
    /// A `null` list gives `null`. The fold stops at the first `false`. A
    /// `null` predicate result makes the result `null` unless a later step
    /// gives `false`.
    fn all_reduce(&self, fold: &Fold, predicate: ExprId, row: &Row) -> Result<Value> {
        let Some(items) = self.fold_items(fold, row)? else {
            return Ok(Value::Null);
        };
        let mut inner = row.clone();
        inner[fold.accumulator.0] = Some(Rc::new(self.eval(fold.init, row)?));
        let mut result = Some(true);
        for item in items {
            self.fold_step(fold, item, &mut inner)?;
            match truth(&self.eval(predicate, &inner)?, "allReduce")? {
                Some(false) => return Ok(Value::Boolean(false)),
                None => result = None,
                Some(true) => {}
            }
        }

        Ok(from_truth(result))
    }

    /// The list that a fold walks, or `None` for `null`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::TypeMismatch`] for a value that is not a list.
    fn fold_items(&self, fold: &Fold, row: &Row) -> Result<Option<Vec<Value>>> {
        match self.eval(fold.list, row)? {
            Value::Null => Ok(None),
            Value::List(items) => Ok(Some(items)),
            other => Err(type_error("reduce", &other)),
        }
    }

    /// One step of a fold: binds `item`, then stores the next accumulator
    /// value in `inner`.
    fn fold_step(&self, fold: &Fold, item: Value, inner: &mut Row) -> Result<()> {
        inner[fold.variable.0] = Some(Rc::new(item));
        let next = self.eval(fold.expression, inner)?;
        inner[fold.accumulator.0] = Some(Rc::new(next));
        Ok(())
    }

    /// `{variable IN list WHERE filter | key: value}`, or with a map
    /// source `{key_variable: variable IN map WHERE filter | key: value}`.
    ///
    /// A `null` source gives `null`. The variables bind in a copy of `row`.
    /// When two entries have the same key, the later one wins.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::TypeMismatch`] for a source of the wrong type
    /// and for a key that is not a string.
    fn map_comprehension(&self, mc: &MapComprehension, row: &Row) -> Result<Value> {
        let entries: Vec<(Option<Value>, Value)> =
            match (self.eval(mc.source, row)?, mc.key_variable) {
                (Value::Null, _) => return Ok(Value::Null),
                (Value::List(items), None) => items.into_iter().map(|v| (None, v)).collect(),
                (Value::Map(map), Some(_)) => map
                    .into_iter()
                    .map(|(k, v)| (Some(Value::String(k)), v))
                    .collect(),
                (other, _) => return Err(type_error("map comprehension", &other)),
            };
        let mut inner = row.clone();
        let mut out = Properties::new();
        for (entry_key, entry_value) in entries {
            if let (Some(binding), Some(k)) = (mc.key_variable, entry_key) {
                inner[binding.0] = Some(Rc::new(k));
            }
            inner[mc.variable.0] = Some(Rc::new(entry_value));
            if let Some(filter) = mc.filter
                && !self.is_true(filter, &inner)?
            {
                continue;
            }

            let Value::String(key) = self.eval(mc.key, &inner)? else {
                return Err(CypherError::TypeMismatch(
                    "a map comprehension key must be a string".into(),
                ));
            };
            out.insert(key, self.eval(mc.value, &inner)?);
        }

        Ok(Value::Map(out))
    }

    /// `s'text {expr} text'`: the parts joined, each `{expr}` as `toString`
    /// gives it. A `null` part makes the whole string `null`.
    fn interpolated_string(&self, parts: &[InterpolatedPart], row: &Row) -> Result<Value> {
        let mut out = String::new();
        for part in parts {
            match part {
                InterpolatedPart::Text(text) => out.push_str(text),
                InterpolatedPart::Expr(e) => match interpolated_text(self.eval(*e, row)?)? {
                    Some(text) => out.push_str(&text),
                    None => return Ok(Value::Null),
                },
            }
        }

        Ok(Value::String(out))
    }

    /// `n:A:B`: whether the node `base` has all `labels`.
    ///
    /// A `null` base gives `null`. A node that is not in the graph has no
    /// labels.
    fn node_labels(&self, base: ExprId, labels: &[LabelId], row: &Row) -> Result<Value> {
        let q = self.q;
        match self.eval(base, row)? {
            Value::Null => Ok(Value::Null),
            Value::Node(n) => {
                let node = self.graph().node(n);
                Ok(Value::Boolean(node.is_some_and(|w| {
                    labels.iter().all(|l| w.has_label(&q.labels[l.0]))
                })))
            }
            other => Err(type_error("label predicate", &other)),
        }
    }

    /// `x:(A|B)`: a label expression on a node or a relationship type
    /// expression on a relationship.
    ///
    /// A `null` base gives `null`. An element that is not in the graph
    /// gives `false`.
    fn label_check(&self, base: ExprId, expression: &LabelExpr, row: &Row) -> Result<Value> {
        match self.eval(base, row)? {
            Value::Null => Ok(Value::Null),
            Value::Node(n) => {
                let Some(w) = self.graph().node(n) else {
                    return Ok(Value::Boolean(false));
                };
                let any = w.labels().next().is_some();
                Ok(Value::Boolean(self.label_expr_matches(
                    expression,
                    &|l| w.has_label(l),
                    any,
                    false,
                    row,
                )?))
            }
            Value::Relationship(e) => {
                let Some(w) = self.graph().edge(e) else {
                    return Ok(Value::Boolean(false));
                };
                let ty = w.rel_type();
                Ok(Value::Boolean(self.label_expr_matches(
                    expression,
                    &|t| t == ty,
                    true,
                    true,
                    row,
                )?))
            }
            other => Err(type_error("label predicate", &other)),
        }
    }

    /// `list[index]` on a list, or `base[key]` on a map, node or
    /// relationship.
    ///
    /// A `null` operand gives `null`. An index out of range gives `null`.
    fn index_access(&self, list: ExprId, index: ExprId, row: &Row) -> Result<Value> {
        let container = self.eval(list, row)?;
        let index = self.eval(index, row)?;
        match (container, index) {
            (Value::Null, _) | (_, Value::Null) => Ok(Value::Null),
            (Value::List(items), Value::Integer(i)) => Ok(list_index(items.len(), i)
                .map(|i| items[i].clone())
                .unwrap_or_default()),
            (Value::List(_), other) => Err(type_error("list index", &other)),
            (
                base @ (Value::Map(_) | Value::Node(_) | Value::Relationship(_)),
                Value::String(k),
            ) => self.property(&base, &k),
            (base, _) => Err(type_error("index access", &base)),
        }
    }

    /// `list[start..end]`.
    ///
    /// A `null` list or a `null` bound gives `null`. Negative bounds count
    /// from the end. Bounds are clamped to the list.
    fn list_slice(
        &self,
        list: ExprId,
        start: Option<ExprId>,
        end: Option<ExprId>,
        row: &Row,
    ) -> Result<Value> {
        let items = match self.eval(list, row)? {
            Value::Null => return Ok(Value::Null),
            Value::List(items) => items,
            other => return Err(type_error("list slice", &other)),
        };
        let len = int_from_len(items.len());
        let from = self.slice_bound(start, 0, len, row)?;
        let to = self.slice_bound(end, len, len, row)?;
        let (Some(from), Some(to)) = (from, to) else {
            return Ok(Value::Null);
        };

        Ok(Value::List(if from < to {
            let index = |i: i64| usize::try_from(i).expect("bound is clamped to 0..=len");
            items[index(from)..index(to)].to_vec()
        } else {
            Vec::new()
        }))
    }

    /// One bound of a list slice, clamped to `0..=len`.
    ///
    /// A missing bound gives `default`. A `null` bound gives `None`.
    fn slice_bound(
        &self,
        bound: Option<ExprId>,
        default: i64,
        len: i64,
        row: &Row,
    ) -> Result<Option<i64>> {
        let Some(bound) = bound else {
            return Ok(Some(default));
        };
        match self.eval(bound, row)? {
            Value::Null => Ok(None),
            Value::Integer(i) => Ok(Some(if i < 0 { (len + i).max(0) } else { i.min(len) })),
            other => Err(type_error("list slice", &other)),
        }
    }

    /// `base { .key, .*, key: value }`: a map built from the bound
    /// element or map `base`.
    ///
    /// A `null` base gives `null`.
    fn map_projection(
        &self,
        base: BindingId,
        items: &[MapProjectionItem],
        row: &Row,
    ) -> Result<Value> {
        let q = self.q;
        let base = bound(row, base);
        if base.is_null() {
            return Ok(Value::Null);
        }

        let mut map = Properties::new();
        for item in items {
            match item {
                MapProjectionItem::AllProperties => {
                    map.extend(self.element_properties(&base).unwrap_or_default());
                }
                MapProjectionItem::PropertyLookup { key } => {
                    let k = &q.keys[key.0];
                    map.insert(k.clone(), self.property(&base, k)?);
                }
                MapProjectionItem::Literal { key, value } => {
                    map.insert(q.keys[key.0].clone(), self.eval(*value, row)?);
                }
            }
        }

        Ok(Value::Map(map))
    }

    /// `<`, `=`, `STARTS WITH`, `=~` and the other comparison operators.
    /// See [`compare`] and [`Executor::regex_match`].
    fn compare(&self, op: ComparisonOperator, a: &Value, b: &Value) -> Result<Value> {
        match op {
            ComparisonOperator::RegexMatch => self.regex_match(a, b),
            _ => Ok(compare(op, a, b)),
        }
    }

    /// `text =~ pattern`: whether the whole of `text` matches the regular
    /// expression `pattern`.
    ///
    /// Like `STARTS WITH`, and like Neo4j at runtime, `null` or an operand
    /// that is not a string gives `null`. The pattern uses the syntax of the
    /// `regex` crate, which is close to Java's.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] for an invalid pattern.
    fn regex_match(&self, text: &Value, pattern: &Value) -> Result<Value> {
        let (Value::String(text), Value::String(pattern)) = (text, pattern) else {
            return Ok(Value::Null);
        };

        Ok(Value::Boolean(self.regex(pattern)?.is_match(text)))
    }

    /// The compiled regular expression for `pattern`, anchored at both
    /// ends: `=~` matches the whole string.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] for an invalid pattern.
    fn regex(&self, pattern: &str) -> Result<regex::Regex> {
        if let Some(re) = self.regexes.borrow().get(pattern) {
            return Ok(re.clone());
        }

        let re = regex::Regex::new(&format!(r"\A(?:{pattern})\z"))
            .map_err(|e| CypherError::InvalidQuery(format!("invalid regular expression: {e}")))?;
        let mut cache = self.regexes.borrow_mut();
        // A full cache starts again, so the patterns of the later rows get
        // a place too.
        if cache.len() >= super::REGEX_CACHE_SIZE {
            cache.clear();
        }
        cache.insert(pattern.to_owned(), re.clone());

        Ok(re)
    }

    /// A comparison chain `a < b < c`: `a < b AND b < c`, each operand
    /// evaluated once.
    fn comparison(
        &self,
        left: ExprId,
        operators: &[(ComparisonOperator, ExprId)],
        row: &Row,
    ) -> Result<Value> {
        let mut lhs = self.eval(left, row)?;
        let mut result = Some(true);
        for (op, rhs) in operators {
            let rhs = self.eval(*rhs, row)?;
            match truth(&self.compare(*op, &lhs, &rhs)?, "comparison")? {
                Some(false) => result = Some(false),
                None if result != Some(false) => result = None,
                _ => {}
            }
            lhs = rhs;
        }
        Ok(from_truth(result))
    }

    /// Evaluates a binary operator.
    ///
    /// `AND`, `OR` and `XOR` use three-valued logic. Like Neo4j, `AND` and
    /// `OR` skip the right side when the left side decides the result.
    fn binary(&self, op: BinaryOp, left: ExprId, right: ExprId, row: &Row) -> Result<Value> {
        match op {
            BinaryOp::And | BinaryOp::Or | BinaryOp::Xor => {
                let a = truth(&self.eval(left, row)?, "boolean operator")?;
                // Like Neo4j, a deciding left side skips the right side, so a
                // guard such as `d <> 0 AND 10 / d > 1` cannot fail.
                match (op, a) {
                    (BinaryOp::And, Some(false)) => return Ok(Value::Boolean(false)),
                    (BinaryOp::Or, Some(true)) => return Ok(Value::Boolean(true)),
                    _ => {}
                }

                let b = truth(&self.eval(right, row)?, "boolean operator")?;
                Ok(from_truth(logic(op, a, b)))
            }
            BinaryOp::In => self.in_list(left, right, row),
            BinaryOp::Concat => concat(self.eval(left, row)?, self.eval(right, row)?),
            BinaryOp::Is | BinaryOp::IsNot => {
                Err(CypherError::Unsupported(format!("operator {op:?}")))
            }
            _ => {
                let a = self.eval(left, row)?;
                let b = self.eval(right, row)?;
                match comparison_op(op) {
                    Some(c) => self.compare(c, &a, &b),
                    None => arithmetic(op, a, b),
                }
            }
        }
    }

    /// `CASE`: the `THEN` of the first `WHEN` that holds, else the `ELSE`,
    /// else `null`.
    ///
    /// With a scrutinee, a `WHEN` holds when it equals the scrutinee. A
    /// `null` scrutinee matches no `WHEN`. Without one, a `WHEN` must be
    /// `true`; `null` does not hold.
    fn case(&self, case: &CaseExpr, row: &Row) -> Result<Value> {
        let scrutinee = case.scrutinee.map(|s| self.eval(s, row)).transpose()?;
        for alt in &case.alternatives {
            let when = self.eval(alt.when, row)?;
            let hit = match &scrutinee {
                Some(s) => s.cypher_eq(&when) == Some(true),
                None => truth(&when, "CASE WHEN")? == Some(true),
            };
            if hit {
                return self.eval(alt.then, row);
            }
        }
        case.default.map_or(Ok(Value::Null), |d| self.eval(d, row))
    }

    /// `base.key` on a node, relationship or map.
    fn property(&self, base: &Value, key: &str) -> Result<Value> {
        self.check_alive(base)?;
        let graph = self.graph();
        Ok(match base {
            Value::Null => Value::Null,
            Value::Node(n) => graph
                .node(*n)
                .and_then(|w| w.property(key))
                .cloned()
                .unwrap_or_default(),
            Value::Relationship(e) => graph
                .edge(*e)
                .and_then(|w| w.property(key))
                .cloned()
                .unwrap_or_default(),
            Value::Map(map) => map.get(key).cloned().unwrap_or_default(),
            other => return Err(type_error("property access", other)),
        })
    }

    /// Reading a node or relationship deleted earlier in the query is an
    /// error.
    fn check_alive(&self, value: &Value) -> Result<()> {
        let deleted = match value {
            Value::Node(n) => !self.node_alive(*n),
            Value::Relationship(e) => !self.edge_alive(*e),
            _ => false,
        };
        if deleted {
            Err(CypherError::RuntimeError(format!(
                "{} was deleted earlier in the query",
                value.type_name().to_lowercase()
            )))
        } else {
            Ok(())
        }
    }

    /// The properties of a node or relationship, or a map itself.
    pub(super) fn element_properties(&self, value: &Value) -> Option<Properties> {
        let graph = self.graph();
        let collect = |it: &mut dyn Iterator<Item = (&str, &Value)>| {
            it.map(|(k, v)| (k.to_owned(), v.clone())).collect()
        };
        match value {
            Value::Node(n) => graph.node(*n).map(|w| collect(&mut w.properties())),
            Value::Relationship(e) => graph.edge(*e).map(|w| collect(&mut w.properties())),
            Value::Map(m) => Some(m.clone()),
            _ => None,
        }
    }

    /// Calls a scalar function on the evaluated `args`.
    ///
    /// `timestamp()` returns the start time of the query. `exists()` does
    /// not evaluate a pattern argument as a value. It checks for a match.
    /// Functions that read the graph go to [`Executor::graph_function`].
    fn call(&self, f: Function, args: &[ExprId], row: &Row) -> Result<Value> {
        let Function::Scalar(f) = f else {
            return Err(CypherError::InvalidQuery(
                "aggregate function in a non-aggregating context".into(),
            ));
        };
        if f == Scalar::Timestamp {
            if !args.is_empty() {
                return Err(CypherError::InvalidQuery(
                    "timestamp() expects no arguments".into(),
                ));
            }
            return Ok(Value::Integer(self.started_ms));
        }
        if f == Scalar::Exists {
            let [arg] = args else {
                return Err(CypherError::InvalidQuery(
                    "exists() expects 1 argument".into(),
                ));
            };
            return Ok(match &self.q.hir.arenas.expressions.get(*arg).kind {
                ExprKind::PatternExpr(_) => self.eval(*arg, row)?,
                _ => Value::Boolean(!self.eval(*arg, row)?.is_null()),
            });
        }
        let args = args
            .iter()
            .map(|&a| self.eval(a, row))
            .collect::<Result<Vec<_>>>()?;
        match f {
            Scalar::Id
            | Scalar::Labels
            | Scalar::Type
            | Scalar::Properties
            | Scalar::Keys
            | Scalar::StartNode
            | Scalar::EndNode
            | Scalar::Nodes
            | Scalar::Relationships
            | Scalar::Length => self.graph_function(f, args),
            _ => functions::call(f, args),
        }
    }

    /// Functions that read the graph or a path: `id`, `labels`, `type`,
    /// `properties`, `keys`, `startNode`, `endNode`, `nodes`,
    /// `relationships` and `length`. A `null` argument gives `null`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when there is not exactly one
    /// argument. Returns [`CypherError::RuntimeError`] when `labels`,
    /// `properties` or `keys` read a deleted element. Returns
    /// [`CypherError::TypeMismatch`] for an argument of the wrong type.
    fn graph_function(&self, f: Scalar, args: Vec<Value>) -> Result<Value> {
        let [arg] = <[Value; 1]>::try_from(args)
            .map_err(|_| CypherError::InvalidQuery(format!("{f:?}() expects 1 argument")))?;
        // Labels and properties of deleted elements are gone; their identity
        // and type are not.
        if matches!(f, Scalar::Labels | Scalar::Properties | Scalar::Keys) {
            self.check_alive(&arg)?;
        }
        let graph = self.graph();
        Ok(match (f, arg) {
            (_, Value::Null) => Value::Null,
            (Scalar::Id, Value::Node(n)) => Value::Integer(int_from_len(n.index())),
            (Scalar::Id, Value::Relationship(e)) => Value::Integer(int_from_len(e.index())),
            (Scalar::Labels, Value::Node(n)) => Value::List(
                graph
                    .node(n)
                    .map(|w| w.labels().map(Value::from).collect())
                    .unwrap_or_default(),
            ),
            (Scalar::Type, Value::Relationship(e)) => graph
                .edge(e)
                .map_or(Value::Null, |w| Value::from(w.rel_type())),
            (Scalar::Properties, v @ (Value::Node(_) | Value::Relationship(_) | Value::Map(_))) => {
                self.element_properties(&v).map_or(Value::Null, Value::Map)
            }
            (Scalar::Keys, Value::Node(n)) => Value::List(
                graph
                    .node(n)
                    .map(|w| w.properties().map(|(k, _)| Value::from(k)).collect())
                    .unwrap_or_default(),
            ),
            (Scalar::Keys, Value::Relationship(e)) => Value::List(
                graph
                    .edge(e)
                    .map(|w| w.properties().map(|(k, _)| Value::from(k)).collect())
                    .unwrap_or_default(),
            ),
            (Scalar::Keys, Value::Map(m)) => Value::List(m.into_keys().map(Value::from).collect()),
            (Scalar::StartNode | Scalar::EndNode, Value::Relationship(e)) => {
                graph.endpoints(e).map_or(Value::Null, |(s, t)| {
                    Value::Node(if f == Scalar::StartNode { s } else { t })
                })
            }
            (Scalar::Nodes, Value::Path(p)) => {
                Value::List(p.nodes.into_iter().map(Value::Node).collect())
            }
            (Scalar::Relationships, Value::Path(p)) => Value::List(
                p.relationships
                    .into_iter()
                    .map(Value::Relationship)
                    .collect(),
            ),
            (Scalar::Length, Value::Path(p)) => Value::Integer(int_from_len(p.relationships.len())),
            (Scalar::Length, v @ (Value::String(_) | Value::List(_))) => {
                functions::call(Scalar::Size, vec![v])?
            }
            (f, v) => return Err(type_error(&format!("{f:?}()"), &v)),
        })
    }
}

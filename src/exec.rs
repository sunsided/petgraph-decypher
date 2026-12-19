//! Executes a prepared [`Query`] directly on decypher's HIR.
//!
//! Rows are vectors of slots indexed by HIR [`BindingId`]: `None` is an
//! unbound variable. Each operation of a query part maps the current rows to
//! new ones.
//!
//! [`BindingId`]: decypher::hir::BindingId

mod eval;
pub(crate) mod functions;
mod mutate;
mod pattern;
mod subquery;
mod type_predicate;
mod value_type;

use std::cell::{Cell, RefCell};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use decypher::hir::ops::{
    CreateOp, DeleteOp, FilterOp, ForeachOp, MatchMode, MatchOp, MergeOp, Operation, ProjectOp,
    SortDirection, SortOp, UnwindOp,
};
use decypher::hir::{BindingId, ExprId};
use petgraph::Direction;
use petgraph::graph::{EdgeIndex, NodeIndex};

use crate::error::CypherError;
use crate::graph::CypherGraph;
use crate::prepared::{Branch, Query, Unit};
use crate::result::QueryResult;
use crate::value::{Properties, Value};
use functions::{Accumulator, Function};

pub(crate) use mutate::{Access, ReadOnly, ReadWrite};

/// One row of bindings, indexed by [`BindingId`]: `None` is an unbound
/// variable.
///
/// The slots share their values, so a copy of a row (one per `UNWIND` item or
/// match) copies pointers and not the lists and maps in the row.
pub(crate) type Row = Vec<Option<Rc<Value>>>;

/// The result of every fallible step of the executor.
type Result<T> = std::result::Result<T, CypherError>;

/// The value of `binding` in `row`; `null` when it is unbound.
pub(crate) fn bound(row: &Row, binding: BindingId) -> Value {
    row.get(binding.0)
        .and_then(|slot| slot.as_deref().cloned())
        .unwrap_or_default()
}

/// Query parameters by name (without the leading `$`).
pub type Parameters = std::collections::HashMap<String, Value>;

/// Runs one prepared query on a graph through an [`Access`].
///
/// The executor holds the state of one run: parameter values, the unit that
/// expressions resolve against, and the elements that `DELETE` marks. It
/// lives for one call of [`Executor::run`] only.
pub(crate) struct Executor<'q, A: Access> {
    /// The prepared query: its units and its statements.
    query: &'q Query,
    /// The unit (HIR arenas and names) of the branch being executed.
    q: Cell<&'q Unit>,
    /// The graph, and the undo log of the changes to it.
    access: A,
    /// Parameter values per unit, indexed by its `ParameterId`s.
    unit_params: Vec<Vec<Value>>,
    /// The index of `q` in the query's units.
    unit: Cell<usize>,
    /// Row width of `q`: its number of bindings.
    slots: Cell<usize>,
    /// Nodes that `DELETE` marks. [`Executor::apply_deletes`] removes them
    /// after the last statement; until then, the search skips them.
    deleted_nodes: HashSet<NodeIndex>,
    /// Relationships that `DELETE` marks, or that `DETACH DELETE` marks with
    /// their nodes. Removed together with [`Executor::deleted_nodes`].
    deleted_edges: HashSet<EdgeIndex>,
    /// When the query started, in milliseconds since the Unix epoch:
    /// `timestamp()` returns the same value for the whole query.
    started_ms: i64,
    /// The compiled patterns of `=~`, by pattern text. Holds at most
    /// [`REGEX_CACHE_SIZE`] patterns; a full cache is cleared before it
    /// takes the next one.
    regexes: RefCell<HashMap<String, regex::Regex>>,
}

/// The most `=~` patterns that one query keeps compiled.
const REGEX_CACHE_SIZE: usize = 64;

impl<'q, A: Access> Executor<'q, A> {
    /// Runs every statement; the result is the last statement's.
    ///
    /// On an error, the executor rolls back every change through
    /// [`Access::rollback`], so the graph stays as it was.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when a parameter of the query
    /// has no value in `params`. Returns any error of a statement or of the
    /// deferred deletes.
    pub(crate) fn run(query: &'q Query, access: A, params: &Parameters) -> Result<QueryResult> {
        let unit_params = query
            .units
            .iter()
            .map(|unit| {
                unit.parameters
                    .iter()
                    .map(|name| {
                        params.get(name).cloned().ok_or_else(|| {
                            CypherError::InvalidQuery(format!("missing parameter ${name}"))
                        })
                    })
                    .collect::<Result<Vec<_>>>()
            })
            .collect::<Result<Vec<_>>>()?;
        let mut ex = Executor {
            query,
            q: Cell::new(&query.units[0]),
            access,
            unit_params,
            unit: Cell::new(0),
            slots: Cell::new(0),
            deleted_nodes: HashSet::new(),
            deleted_edges: HashSet::new(),
            started_ms: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX)),
            regexes: RefCell::new(HashMap::new()),
        };
        ex.enter_unit(0);
        match ex.run_statements() {
            Ok(result) => Ok(result),
            Err(e) => {
                ex.access.rollback();
                Err(e)
            }
        }
    }

    /// Makes `unit` the one expressions, names and parameters resolve
    /// against, and returns the unit that was current before.
    fn enter_unit(&self, unit: usize) -> usize {
        let q = &self.query.units[unit];
        self.q.set(q);
        self.slots.set(q.hir.arenas.bindings.iter().count());
        self.unit.replace(unit)
    }

    /// The unit that expressions, names and parameters resolve against.
    pub(super) fn q(&self) -> &'q Unit {
        self.q.get()
    }

    /// The value of a parameter of the current unit.
    pub(super) fn param(&self, id: decypher::hir::arena::ParameterId) -> &Value {
        &self.unit_params[self.unit.get()][id.0]
    }

    /// Runs the statements in order and applies the deferred deletes at the
    /// end. Each statement concatenates the rows of its `UNION` branches.
    /// Only the last statement gives the result.
    fn run_statements(&mut self) -> Result<QueryResult> {
        let mut result = QueryResult::default();
        for statement in &self.query.statements {
            let mut rows = Vec::new();
            for branch in &statement.branches {
                rows.extend(self.run_branch(branch)?);
            }
            if statement.distinct {
                dedup(&mut rows, Clone::clone);
            }
            let columns = statement
                .branches
                .first()
                .map(|b| b.columns.clone())
                .unwrap_or_default();
            result = QueryResult::new(columns, rows);
        }
        self.apply_deletes()?;
        Ok(result)
    }

    /// Runs the query parts of one `UNION` branch, starting from one empty
    /// row. Returns the output columns of each row, or no rows when the
    /// branch has no `RETURN`.
    fn run_branch(&mut self, branch: &Branch) -> Result<Vec<Vec<Value>>> {
        self.enter_unit(branch.unit);
        let mut rows = vec![vec![None; self.slots.get()]];
        for part in &self.q().hir.parts[branch.parts.clone()] {
            rows = self.ops(&part.operations, rows)?;
        }
        if !branch.returns {
            return Ok(Vec::new());
        }
        Ok(rows
            .into_iter()
            .map(|row| branch.outputs.iter().map(|&b| bound(&row, b)).collect())
            .collect())
    }

    /// Runs `ops` in order, each on the rows of the one before.
    fn ops(&mut self, ops: &'q [Operation], mut rows: Vec<Row>) -> Result<Vec<Row>> {
        for (i, op) in ops.iter().enumerate() {
            rows = self.op(op, rows, &ops[i + 1..])?;
        }

        Ok(rows)
    }

    /// Runs one operation on `rows`. `rest` holds the operations that follow
    /// it, which tell a `MATCH` how many rows it must find.
    fn op(&mut self, op: &'q Operation, rows: Vec<Row>, rest: &[Operation]) -> Result<Vec<Row>> {
        match op {
            Operation::Create(c) => self.create(c, rows),
            Operation::Merge(m) => self.merge_rows(m, rows),
            Operation::Set(s) => {
                for row in &rows {
                    self.set_items(&s.items, row)?;
                }

                Ok(rows)
            }
            Operation::Remove(r) => {
                for row in &rows {
                    self.remove_items(&r.items, row)?;
                }

                Ok(rows)
            }
            Operation::Delete(d) => {
                self.delete_rows(d, &rows)?;
                Ok(rows)
            }
            Operation::Foreach(f) => {
                self.foreach(f, &rows)?;
                Ok(rows)
            }
            Operation::CallSubquery(c) => self.call_subquery(op, c, rows),
            _ => self.read_op(op, rows, rest, None),
        }
    }

    /// Runs an operation that does not change the graph. Subquery
    /// expressions run their bodies through this, so they cannot change the
    /// graph either. `tail` is the most rows that the caller uses from the
    /// end of `rest`; see [`Executor::rows_needed`].
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] for an operation that changes
    /// the graph, and the errors of the operation.
    fn read_op(
        &self,
        op: &'q Operation,
        rows: Vec<Row>,
        rest: &[Operation],
        tail: Option<usize>,
    ) -> Result<Vec<Row>> {
        match op {
            Operation::Match(m) => self.match_rows(m, &rows, rest, tail),
            Operation::OptionalMatch(m) => self.optional_match(m, rows),
            Operation::Unwind(u) => self.unwind(u, rows),
            Operation::Filter(f) => self.filter(f, rows),
            Operation::Project(p) => self.project(p, rows),
            Operation::Aggregate(a) => self.aggregate(a, &rows),
            Operation::Sort(s) => self.sort(s, rows),
            Operation::Skip(s) => {
                let n = self.count(s.count, "SKIP")?;
                Ok(rows.into_iter().skip(n).collect())
            }
            Operation::Limit(l) => {
                let n = self.count(l.count, "LIMIT")?;
                Ok(rows.into_iter().take(n).collect())
            }
            Operation::Return(_) | Operation::Finish => Ok(rows),
            Operation::CallSubquery(c) => self.call_subquery_read(op, c, rows),
            Operation::CallProcedure(_) => Err(CypherError::Unsupported("procedure calls".into())),
            Operation::LoadCsv(_) => Err(CypherError::Unsupported("LOAD CSV".into())),
            Operation::Union(_) => Err(CypherError::Unsupported("nested UNION".into())),
            Operation::Show(_) => Err(CypherError::Unsupported("SHOW commands".into())),
            Operation::Create(_)
            | Operation::Merge(_)
            | Operation::Set(_)
            | Operation::Remove(_)
            | Operation::Delete(_)
            | Operation::Foreach(_) => Err(CypherError::InvalidQuery(
                "EXISTS, COUNT and COLLECT subqueries cannot change the graph".into(),
            )),
        }
    }

    /// `MATCH`: every match of the pattern for each row.
    ///
    /// `rest` and `tail` give the most rows that the operations after the
    /// `MATCH` need. The search stops when it has found that many.
    fn match_rows(
        &self,
        m: &MatchOp,
        rows: &[Row],
        rest: &[Operation],
        tail: Option<usize>,
    ) -> Result<Vec<Row>> {
        reject_match_mode(m)?;
        let limit = self.rows_needed(rest, tail)?;
        let mut out = Vec::new();
        for row in rows {
            let remaining = limit.map(|l| l.saturating_sub(out.len()));
            if remaining == Some(0) {
                break;
            }

            out.extend(self.match_pattern(&m.pattern, row, &m.predicates, remaining)?);
        }

        Ok(out)
    }

    /// `OPTIONAL MATCH`: every match of the pattern for each row, or the
    /// row with the new variables set to `null` when there is no match.
    fn optional_match(&self, m: &MatchOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        reject_match_mode(m)?;
        let mut out = Vec::new();
        for row in rows {
            let matches = self.match_pattern(&m.pattern, &row, &m.predicates, None)?;
            if matches.is_empty() {
                out.push(pattern::null_unbound(&m.pattern, row));
            } else {
                out.extend(matches);
            }
        }

        Ok(out)
    }

    /// `UNWIND`: one row per item of the list.
    ///
    /// A `null` gives no rows. A value that is not a list gives one row.
    fn unwind(&self, u: &UnwindOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        let mut out = Vec::new();
        for row in rows {
            let items = match self.eval(u.expression, &row)? {
                Value::Null => continue,
                Value::List(items) => items,
                other => vec![other],
            };
            for item in items {
                let mut row = row.clone();
                row[u.variable.0] = Some(Rc::new(item));
                out.push(row);
            }
        }

        Ok(out)
    }

    /// `WHERE`: keeps the rows for which the predicate is `true`.
    fn filter(&self, f: &FilterOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            if self.is_true(f.predicate, &row)? {
                out.push(row);
            }
        }

        Ok(out)
    }

    /// `ORDER BY`: a stable sort of the rows by the sort keys.
    ///
    /// The executor evaluates the keys once per row, before it sorts.
    fn sort(&self, s: &SortOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        let mut keyed = Vec::with_capacity(rows.len());
        for row in rows {
            let keys = s
                .items
                .iter()
                .map(|item| self.eval(item.expression, &row))
                .collect::<Result<Vec<_>>>()?;
            keyed.push((keys, row));
        }

        keyed.sort_by(|(a, _), (b, _)| {
            s.items
                .iter()
                .zip(a.iter().zip(b))
                .map(|(item, (x, y))| match item.direction {
                    SortDirection::Ascending => x.order(y),
                    SortDirection::Descending => y.order(x),
                })
                .find(|o| o.is_ne())
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Ok(keyed.into_iter().map(|(_, row)| row).collect())
    }

    /// `CREATE`: creates the pattern once per row and binds its new
    /// elements in the row.
    fn create(&mut self, c: &CreateOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        mutate::check_creatable(&c.pattern)?;
        let mut out = Vec::with_capacity(rows.len());
        for mut row in rows {
            self.create_pattern(&c.pattern, &mut row, false)?;
            out.push(row);
        }

        Ok(out)
    }

    /// `MERGE`: the rows of [`Executor::merge`] for each row.
    fn merge_rows(&mut self, m: &MergeOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        // Checked before matching, so the result does not depend on the graph.
        mutate::check_creatable(&m.pattern)?;
        let mut out = Vec::new();
        for row in rows {
            out.extend(self.merge(m, row)?);
        }

        Ok(out)
    }

    /// `DELETE`: marks the targets of each row for deletion.
    fn delete_rows(&mut self, d: &DeleteOp, rows: &[Row]) -> Result<()> {
        for row in rows {
            for &target in &d.targets {
                let value = self.eval(target, row)?;
                self.delete(value, d.detach)?;
            }
        }

        Ok(())
    }

    /// `FOREACH`: runs the inner operations once per list item, each on a
    /// copy of the row with the variable bound.
    ///
    /// A `null` list does nothing. The rows of the inner operations are
    /// discarded.
    fn foreach(&mut self, f: &'q ForeachOp, rows: &[Row]) -> Result<()> {
        for row in rows {
            let items = match self.eval(f.list, row)? {
                Value::Null => continue,
                Value::List(items) => items,
                other => {
                    return Err(CypherError::TypeMismatch(format!(
                        "FOREACH expects a list, got {}",
                        other.type_name()
                    )));
                }
            };
            for item in items {
                let mut inner = row.clone();
                inner[f.variable.0] = Some(Rc::new(item));
                self.ops(&f.operations, vec![inner])?;
            }
        }

        Ok(())
    }

    /// `WITH` / `RETURN` items. Earlier bindings stay in the row: `ORDER BY`
    /// and `WHERE` after a projection may still read them, and later clauses
    /// cannot name them.
    fn project(&self, p: &ProjectOp, rows: Vec<Row>) -> Result<Vec<Row>> {
        let mut out = Vec::with_capacity(rows.len());
        for mut row in rows {
            let values = p
                .items
                .iter()
                .map(|item| self.eval(item.expression, &row))
                .collect::<Result<Vec<_>>>()?;
            for (item, value) in p.items.iter().zip(values) {
                row[item.alias.0] = Some(Rc::new(value));
            }
            out.push(row);
        }
        if p.distinct {
            dedup(&mut out, |row| {
                p.items.iter().map(|i| bound(row, i.alias)).collect()
            });
        }
        Ok(out)
    }

    /// Groups `rows` by the grouping keys and feeds each group's
    /// accumulators. Each group gives one new row with only the keys and the
    /// aggregates bound.
    ///
    /// Without grouping keys, no input rows still give one row (for example,
    /// `count(*)` is 0). With grouping keys, no input rows give no rows.
    fn aggregate(&self, a: &decypher::hir::ops::AggregateOp, rows: &[Row]) -> Result<Vec<Row>> {
        let mut groups: Vec<(Vec<Value>, Vec<Accumulator>)> = Vec::new();
        let mut index: BTreeMap<Ordered, usize> = BTreeMap::new();
        let new_group = |q: &Unit| {
            a.aggregates
                .iter()
                .map(|item| match q.functions[item.function.0] {
                    Function::Aggregate(f) => {
                        f.check_arity(item.args.len())?;
                        Ok(Accumulator::new(f, item.distinct))
                    }
                    Function::Scalar(_) => Err(CypherError::InvalidQuery(
                        "aggregation uses a non-aggregate function".into(),
                    )),
                })
                .collect::<Result<Vec<_>>>()
        };
        for row in rows {
            let key = a
                .grouping_keys
                .iter()
                .map(|k| self.eval(k.expression, row))
                .collect::<Result<Vec<_>>>()?;
            let group = match index.entry(Ordered(key)) {
                Entry::Occupied(e) => *e.get(),
                Entry::Vacant(e) => {
                    groups.push((e.key().0.clone(), new_group(self.q())?));
                    *e.insert(groups.len() - 1)
                }
            };
            for (item, acc) in a.aggregates.iter().zip(&mut groups[group].1) {
                if item.args.is_empty() {
                    acc.add(None);
                } else {
                    let args = item
                        .args
                        .iter()
                        .map(|&e| self.eval(e, row))
                        .collect::<Result<Vec<_>>>()?;
                    acc.add(Some(args));
                }
            }
        }
        if groups.is_empty() && a.grouping_keys.is_empty() {
            groups.push((Vec::new(), new_group(self.q())?));
        }
        let mut out = Vec::with_capacity(groups.len());
        for (key, accs) in groups {
            let mut row = vec![None; self.slots.get()];
            for (k, value) in a.grouping_keys.iter().zip(key) {
                row[k.alias.0] = Some(Rc::new(value));
            }
            for (item, acc) in a.aggregates.iter().zip(accs) {
                row[item.alias.0] = Some(Rc::new(acc.finish()?));
            }
            out.push(row);
        }
        Ok(out)
    }

    /// The most rows that the operations in `rest` use, when they map rows
    /// one to one up to a `LIMIT`, or up to the end of `rest` when the caller
    /// uses at most `tail` rows: a `MATCH` before them can then stop early.
    /// `None` when they can use every row, or when a `SKIP` / `LIMIT` count
    /// can change between evaluations (`rand()`).
    fn rows_needed(&self, rest: &[Operation], tail: Option<usize>) -> Result<Option<usize>> {
        let no_row = Row::new();
        let mut skipped = 0_usize;
        for op in rest {
            match op {
                Operation::Project(p) if !p.distinct => {}
                Operation::Return(_) | Operation::Finish => {}
                Operation::Skip(s) if self.is_fixed(s.count, &no_row) => {
                    skipped = skipped.saturating_add(self.count(s.count, "SKIP")?);
                }
                Operation::Limit(l) if self.is_fixed(l.count, &no_row) => {
                    return Ok(Some(skipped.saturating_add(self.count(l.count, "LIMIT")?)));
                }
                _ => return Ok(None),
            }
        }

        Ok(tail.map(|t| skipped.saturating_add(t)))
    }

    /// The row count of `SKIP` / `LIMIT`: a non-negative integer.
    fn count(&self, expr: ExprId, clause: &str) -> Result<usize> {
        match self.eval(expr, &vec![None; self.slots.get()])? {
            // Saturates: no result has more than usize::MAX rows.
            Value::Integer(n) if n >= 0 => Ok(usize::try_from(n).unwrap_or(usize::MAX)),
            other => Err(CypherError::InvalidQuery(format!(
                "{clause} expects a non-negative integer, got {other}"
            ))),
        }
    }

    /// Whether a predicate holds: `null` does not, a non-boolean is an error.
    fn is_true(&self, expr: ExprId, row: &Row) -> Result<bool> {
        match self.eval(expr, row)? {
            Value::Boolean(b) => Ok(b),
            Value::Null => Ok(false),
            other => Err(CypherError::TypeMismatch(format!(
                "a predicate must be a boolean, got {}",
                other.type_name()
            ))),
        }
    }

    /// The graph that the query reads.
    fn graph(&self) -> &A::G {
        self.access.graph()
    }

    /// Whether `node` is not marked for deletion by this query.
    pub(crate) fn node_alive(&self, node: NodeIndex) -> bool {
        !self.deleted_nodes.contains(&node)
    }

    /// Whether `edge` is not marked for deletion by this query.
    pub(crate) fn edge_alive(&self, edge: EdgeIndex) -> bool {
        !self.deleted_edges.contains(&edge)
    }

    /// Marks the elements of `value` for deletion; `null` deletes nothing.
    ///
    /// A path marks all of its relationships and nodes. With `detach`, a
    /// node also marks all of its relationships. The graph does not change
    /// until [`Executor::apply_deletes`].
    fn delete(&mut self, value: Value, detach: bool) -> Result<()> {
        match value {
            Value::Null => Ok(()),
            Value::Node(n) => {
                if detach {
                    let edges: Vec<EdgeIndex> = [Direction::Outgoing, Direction::Incoming]
                        .into_iter()
                        .flat_map(|d| self.graph().edges_of(n, d).map(|(e, _)| e))
                        .collect();
                    self.deleted_edges.extend(edges);
                }
                self.deleted_nodes.insert(n);
                Ok(())
            }
            Value::Relationship(e) => {
                self.deleted_edges.insert(e);
                Ok(())
            }
            Value::Path(p) => {
                self.deleted_edges.extend(p.relationships);
                for n in p.nodes {
                    self.delete(Value::Node(n), detach)?;
                }
                Ok(())
            }
            other => Err(CypherError::TypeMismatch(format!(
                "DELETE expects a node, relationship or path, got {}",
                other.type_name()
            ))),
        }
    }

    /// Removes deleted elements once the query has run, refusing to leave
    /// relationships without an end node.
    fn apply_deletes(&mut self) -> Result<()> {
        if self.deleted_nodes.is_empty() && self.deleted_edges.is_empty() {
            return Ok(());
        }
        for &n in &self.deleted_nodes {
            let connected = [Direction::Outgoing, Direction::Incoming]
                .into_iter()
                .flat_map(|d| self.graph().edges_of(n, d))
                .any(|(e, _)| !self.deleted_edges.contains(&e));
            if connected {
                return Err(CypherError::RuntimeError(
                    "cannot delete a node that still has relationships; use DETACH DELETE".into(),
                ));
            }
        }
        let nodes = self.deleted_nodes.drain().collect();
        let edges = self.deleted_edges.drain().collect();
        self.access.remove(nodes, edges)
    }

    /// Evaluates a property map expression of a pattern.
    fn properties(&self, expr: Option<ExprId>, row: &Row) -> Result<Properties> {
        let Some(expr) = expr else {
            return Ok(Properties::new());
        };
        match self.eval(expr, row)? {
            Value::Map(map) => Ok(map),
            Value::Null => Ok(Properties::new()),
            other => Err(CypherError::TypeMismatch(format!(
                "expected a property map, got {}",
                other.type_name()
            ))),
        }
    }
}

/// Values ordered by [`Value::order`], for grouping and `DISTINCT`.
struct Ordered(Vec<Value>);

impl PartialEq for Ordered {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Ordered {}

impl PartialOrd for Ordered {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ordered {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.0
            .iter()
            .zip(&other.0)
            .map(|(a, b)| a.order(b))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| self.0.len().cmp(&other.0.len()))
    }
}

/// Drops rows whose key is equivalent to an earlier row's, keeping the first.
fn dedup<T>(rows: &mut Vec<T>, key: impl Fn(&T) -> Vec<Value>) {
    let mut seen = std::collections::BTreeSet::new();
    rows.retain(|row| seen.insert(Ordered(key(row))));
}

/// Rejects `MATCH REPEATABLE ELEMENTS`: the search binds each relationship
/// at most once, so it would return fewer rows than the query asks for.
fn reject_match_mode(m: &MatchOp) -> Result<()> {
    if m.mode == MatchMode::DifferentRelationships {
        Ok(())
    } else {
        Err(CypherError::Unsupported("MATCH REPEATABLE ELEMENTS".into()))
    }
}

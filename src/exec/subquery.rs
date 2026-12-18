//! Subqueries: `EXISTS { … }`, `COUNT { … }`, `COLLECT { … }` and
//! `CALL { … }`.
//!
//! Each body is a unit of its own (see [`Subquery`]). It runs once per outer
//! row, with the imported variables set from that row. `EXISTS`, `COUNT`
//! and `COLLECT` run inside an expression, through the read-only
//! operations, so they cannot change the graph. `CALL` runs as a clause and
//! can.

use std::rc::Rc;

use decypher::hir::ops::{CallSubqueryOp, Operation};
use decypher::hir::{BindingId, ExprId, ExprKind};

use super::{Access, Executor, Result, Row, bound, dedup};
use crate::error::CypherError;
use crate::prepared::{Branch, Subquery, SubqueryKey};
use crate::value::{Value, int_from_len};

/// The rows of a subquery body: the returned values of each row, or an
/// empty row for each row of a body without `RETURN`.
type BodyRows = Vec<Vec<Value>>;

/// The first row of a branch body: `null` everywhere except the imported
/// variables, which take their values from `outer`.
fn seeded_row(slots: usize, seeds: &[(BindingId, BindingId)], outer: &Row) -> Row {
    let mut row = vec![None; slots];
    for &(from, to) in seeds {
        row[to.0].clone_from(&outer[from.0]);
    }

    row
}

/// The output of a branch: the returned values of each row, or an empty
/// row each when the branch has no `RETURN`.
fn branch_output(branch: &Branch, rows: Vec<Row>) -> BodyRows {
    rows.into_iter()
        .map(|row| branch.outputs.iter().map(|&b| bound(&row, b)).collect())
        .collect()
}

/// Adds the rows of a `CALL` for the outer `row` to `out`.
///
/// Each returned row extends `row` with the exported variables. A body
/// without `RETURN` keeps `row` once. `OPTIONAL CALL` keeps a row that the
/// body returns nothing for, with the exported variables `null`.
fn join_call(
    call: &CallSubqueryOp,
    returns: bool,
    row: Row,
    results: BodyRows,
    out: &mut Vec<Row>,
) {
    if !returns {
        out.push(row);
        return;
    }

    if results.is_empty() && call.optional {
        let mut row = row;
        for &binding in &call.exported_bindings {
            row[binding.0] = Some(Rc::new(Value::Null));
        }
        out.push(row);
        return;
    }

    for values in results {
        let mut joined = row.clone();
        for (&binding, value) in call.exported_bindings.iter().zip(values) {
            joined[binding.0] = Some(Rc::new(value));
        }
        out.push(joined);
    }
}

impl<'q, A: Access> Executor<'q, A> {
    /// The subquery at `key` of the current unit.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the query preparation did
    /// not record it, which only a change in decypher's lowering causes.
    fn subquery(&self, key: SubqueryKey) -> Result<&'q Subquery> {
        let q = self.q();
        q.subqueries
            .get(&key)
            .ok_or_else(|| CypherError::InvalidQuery("a subquery was not prepared".into()))
    }

    /// The key of the `CALL` operation `op` of the current unit: the
    /// indices of its part and of the operation in it.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::Unsupported`] for a `CALL` that is not an
    /// operation of a query part, such as one inside `FOREACH`.
    fn call_key(&self, op: &Operation) -> Result<SubqueryKey> {
        for (part, query_part) in self.q().hir.parts.iter().enumerate() {
            if let Some(index) = query_part
                .operations
                .iter()
                .position(|o| std::ptr::eq(o, op))
            {
                return Ok(SubqueryKey::Call { part, op: index });
            }
        }

        Err(CypherError::Unsupported(
            "CALL { … } in this position".into(),
        ))
    }

    /// `EXISTS { … }`, `COUNT { … }` and `COLLECT { … }`, the expression
    /// `id` of kind `expr`, for the outer `row`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] for a `COLLECT` body that does
    /// not return exactly one column, and the errors of the body.
    pub(super) fn expr_subquery(&self, id: ExprId, expr: &ExprKind, row: &Row) -> Result<Value> {
        let subquery = self.subquery(SubqueryKey::Expr(id))?;
        match expr {
            ExprKind::ExistsSubquery(_) => {
                let rows = self.body_rows(subquery, row, Some(1))?;
                Ok(Value::Boolean(!rows.is_empty()))
            }
            ExprKind::CountSubquery(_) => {
                let rows = self.body_rows(subquery, row, None)?;
                Ok(Value::Integer(int_from_len(rows.len())))
            }
            _ => {
                let one_column = subquery
                    .statement
                    .branches
                    .iter()
                    .all(|b| b.outputs.len() == 1);
                if !one_column {
                    return Err(CypherError::InvalidQuery(
                        "a COLLECT subquery must return exactly one column".into(),
                    ));
                }

                let rows = self.body_rows(subquery, row, None)?;
                Ok(Value::List(rows.into_iter().flatten().collect()))
            }
        }
    }

    /// The rows of a subquery body for the outer `row`, through the
    /// read-only operations. Stops after the branch that reaches `limit`
    /// rows. A `UNION` body without `ALL` removes duplicate rows.
    fn body_rows(
        &self,
        subquery: &'q Subquery,
        row: &Row,
        limit: Option<usize>,
    ) -> Result<BodyRows> {
        let mut out = Vec::new();
        for (branch, seeds) in subquery.statement.branches.iter().zip(&subquery.seeds) {
            let previous = self.enter_unit(branch.unit);
            let rows = self.read_branch(branch, seeds, row, limit);
            self.enter_unit(previous);
            out.extend(branch_output(branch, rows?));
            if limit.is_some_and(|l| out.len() >= l) {
                break;
            }
        }

        if subquery.statement.distinct {
            dedup(&mut out, Clone::clone);
        }

        Ok(out)
    }

    /// Runs the parts of `branch`, the current unit, through the read-only
    /// operations, starting from the row that `seeds` and `outer` give. The
    /// caller uses at most `limit` rows of the last part.
    fn read_branch(
        &self,
        branch: &Branch,
        seeds: &[(BindingId, BindingId)],
        outer: &Row,
        limit: Option<usize>,
    ) -> Result<Vec<Row>> {
        let mut rows = vec![seeded_row(self.slots.get(), seeds, outer)];
        let parts = &self.q().hir.parts[branch.parts.clone()];
        for (index, part) in parts.iter().enumerate() {
            let tail = limit.filter(|_| index + 1 == parts.len());
            let ops = &part.operations;
            for (i, op) in ops.iter().enumerate() {
                rows = self.read_op(op, rows, &ops[i + 1..], tail)?;
            }
        }

        Ok(rows)
    }

    /// The rows of a `CALL` body for the outer `row`, through all
    /// operations: the body can change the graph.
    fn body_rows_mut(&mut self, subquery: &'q Subquery, row: &Row) -> Result<BodyRows> {
        let mut out = Vec::new();
        for (branch, seeds) in subquery.statement.branches.iter().zip(&subquery.seeds) {
            let previous = self.enter_unit(branch.unit);
            let rows = self.write_branch(branch, seeds, row);
            self.enter_unit(previous);
            out.extend(branch_output(branch, rows?));
        }

        if subquery.statement.distinct {
            dedup(&mut out, Clone::clone);
        }

        Ok(out)
    }

    /// Runs the parts of `branch`, the current unit, through all operations,
    /// starting from the row that `seeds` and `outer` give.
    fn write_branch(
        &mut self,
        branch: &Branch,
        seeds: &[(BindingId, BindingId)],
        outer: &Row,
    ) -> Result<Vec<Row>> {
        let mut rows = vec![seeded_row(self.slots.get(), seeds, outer)];
        let q = self.q();
        for part in &q.hir.parts[branch.parts.clone()] {
            rows = self.ops(&part.operations, rows)?;
        }

        Ok(rows)
    }

    /// `[OPTIONAL] CALL { … }`: runs the body once per row, in order, and
    /// joins each row with the rows the body returns. See [`join_call`].
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Executor::call_key`] and of the body.
    pub(super) fn call_subquery(
        &mut self,
        op: &'q Operation,
        call: &CallSubqueryOp,
        rows: Vec<Row>,
    ) -> Result<Vec<Row>> {
        let subquery = self.subquery(self.call_key(op)?)?;
        let returns = subquery.statement.branches.iter().any(|b| b.returns);
        let mut out = Vec::new();
        for row in rows {
            let results = self.body_rows_mut(subquery, &row)?;
            join_call(call, returns, row, results, &mut out);
        }

        Ok(out)
    }

    /// `CALL { … }` inside a subquery expression: like
    /// [`Executor::call_subquery`], through the read-only operations.
    pub(super) fn call_subquery_read(
        &self,
        op: &'q Operation,
        call: &CallSubqueryOp,
        rows: Vec<Row>,
    ) -> Result<Vec<Row>> {
        let subquery = self.subquery(self.call_key(op)?)?;
        let returns = subquery.statement.branches.iter().any(|b| b.returns);
        let mut out = Vec::new();
        for row in rows {
            let results = self.body_rows(subquery, &row, None)?;
            join_call(call, returns, row, results, &mut out);
        }

        Ok(out)
    }
}

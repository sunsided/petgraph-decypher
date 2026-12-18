//! Prepared queries: parsed and lowered to decypher's HIR once, then executed
//! any number of times.

use std::collections::HashMap;
use std::ops::Range;

use decypher::ValueTypes;
use decypher::ast::clause::Return;
use decypher::ast::query::{
    QueryBody, QueryOption, RegularQuery, SinglePartBody, SingleQuery, SingleQueryKind,
    Statement as AstStatement, Union,
};
use decypher::hir::arena::{HirArenas, Id, Interner};
use decypher::hir::ops::Operation;
use decypher::hir::{BindingId, Catalog, ExprId, ExprKind, HirQuery, LowerConfig, Signature};

use crate::error::CypherError;
use crate::exec::functions::Function;

/// A Cypher query, parsed and analyzed once.
///
/// ```
/// use petgraph::Graph;
/// use petgraph_decypher::{EdgeData, NodeData, Parameters, Query, Value};
///
/// let mut graph = Graph::<NodeData, EdgeData>::new();
/// let create = Query::new("CREATE (:Person {name: $name})")?;
/// for name in ["Alice", "Bob"] {
///     let params = Parameters::from([("name".to_owned(), Value::from(name))]);
///     create.execute_mut(&mut graph, &params)?;
/// }
///
/// let names = Query::new("MATCH (p:Person) RETURN p.name AS name ORDER BY name")?
///     .execute(&graph, &Parameters::new())?;
/// assert_eq!(names.column("name").collect::<Vec<_>>(), [&Value::from("Alice"), &Value::from("Bob")]);
/// # Ok::<(), petgraph_decypher::CypherError>(())
/// ```
#[derive(Debug, Clone)]
pub struct Query {
    /// The lowered query and, after it, one unit per `UNION` branch: each
    /// has its own HIR arenas.
    pub(crate) units: Vec<Unit>,
    /// The `;`-separated statements in source order. The executor runs them
    /// all and returns the rows of the last one.
    pub(crate) statements: Vec<Statement>,
    /// `true` if no operation in any unit creates, merges, sets, removes or
    /// deletes.
    read_only: bool,
}

/// A lowered query with its interned names resolved once.
#[derive(Debug, Clone)]
pub(crate) struct Unit {
    /// The lowered query. Its arenas own the ids that the vectors below
    /// resolve.
    pub hir: HirQuery,
    /// Label names, indexed by their interned id.
    pub labels: Vec<String>,
    /// Relationship type names, indexed by their interned id.
    pub rel_types: Vec<String>,
    /// Property keys, indexed by their interned id.
    pub keys: Vec<String>,
    /// Parameter names without `$`, indexed by their interned id.
    pub parameters: Vec<String>,
    /// The resolved functions, indexed by the interned id of their name.
    pub functions: Vec<Function>,
    /// The subqueries of this unit's expressions and `CALL` clauses. Their
    /// bodies are units of their own, in [`Query::units`].
    pub subqueries: HashMap<SubqueryKey, Subquery>,
}

/// Where a subquery is in its unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum SubqueryKey {
    /// The `EXISTS { … }`, `COUNT { … }` or `COLLECT { … }` expression.
    Expr(ExprId),
    /// The `CALL { … }` at index `op` of the operations of part `part`.
    Call {
        /// The index of the query part.
        part: usize,
        /// The index of the operation in the part.
        op: usize,
    },
}

/// A subquery body, prepared like a statement.
#[derive(Debug, Clone)]
pub(crate) struct Subquery {
    /// The branches of the body: one, or several joined by `UNION`.
    pub statement: Statement,
    /// For each branch, the imported variables: the outer binding and the
    /// binding of the branch that starts with its value.
    pub seeds: Vec<Vec<(BindingId, BindingId)>>,
}

/// One `;`-separated statement: one branch, or several joined by `UNION`.
#[derive(Debug, Clone)]
pub(crate) struct Statement {
    /// The `UNION` branches in source order. Never empty; a statement
    /// without `UNION` has one branch.
    pub branches: Vec<Branch>,
    /// `UNION` (deduplicating) rather than `UNION ALL`.
    pub distinct: bool,
}

/// A single query: a run of parts of one unit and the columns it returns.
#[derive(Debug, Clone)]
pub(crate) struct Branch {
    /// Index into [`Query::units`] of the unit that holds the parts.
    pub unit: usize,
    /// The parts of the unit's HIR that make up this branch. Never empty,
    /// and always in bounds.
    pub parts: Range<usize>,
    /// The column names, one per entry of `outputs`.
    pub columns: Vec<String>,
    /// The binding holding each column.
    pub outputs: Vec<BindingId>,
    /// Whether the branch ends with `RETURN`; otherwise it yields no rows.
    pub returns: bool,
}

/// The error for HIR parts that do not line up with the statements of the
/// AST. Only a change in decypher's lowering causes it.
fn mismatch() -> CypherError {
    CypherError::InvalidQuery("query parts do not match the parsed query".into())
}

impl Unit {
    /// Wraps `hir` and resolves its interned names and functions.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::Unsupported`] if the query calls a function
    /// that this crate does not implement.
    fn new(hir: HirQuery) -> Result<Self, CypherError> {
        let functions = names(&hir.arenas.functions)
            .iter()
            .map(|name| Function::resolve(name))
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Self {
            labels: names(&hir.arenas.labels),
            rel_types: names(&hir.arenas.relationship_types),
            keys: names(&hir.arenas.property_keys),
            parameters: names(&hir.arenas.parameters),
            functions,
            subqueries: HashMap::new(),
            hir,
        })
    }

    /// The branch made of all parts of this unit, the body of a subquery.
    /// The columns are the names of the returned bindings.
    fn subquery_branch(&self, index: usize) -> Branch {
        let last = self.hir.parts.last();
        let returns =
            last.is_some_and(|p| matches!(p.operations.last(), Some(Operation::Return(_))));
        let outputs = match last {
            Some(part) if returns => self
                .hir
                .arenas
                .scopes
                .get(part.output_scope)
                .bindings
                .clone(),
            _ => Vec::new(),
        };
        let columns = outputs
            .iter()
            .map(|&b| self.hir.arenas.bindings.get(b).name.clone())
            .collect();
        Branch {
            unit: index,
            parts: 0..self.hir.parts.len(),
            columns,
            outputs,
            returns,
        }
    }

    /// The branch of `sq`, made of `parts` of this unit.
    fn branch(
        &self,
        index: usize,
        parts: Range<usize>,
        sq: &SingleQuery,
    ) -> Result<Branch, CypherError> {
        if matches!(sq.kind, SingleQueryKind::Block(_)) {
            return Err(CypherError::Unsupported("braced queries { … }".into()));
        }
        // The executor slices the parts by this range, so it must be valid.
        if parts.start >= parts.end || parts.end > self.hir.parts.len() {
            return Err(mismatch());
        }
        let last = &self.hir.parts[parts.end - 1];
        let returns = matches!(last.operations.last(), Some(Operation::Return(_)));
        let outputs = if returns {
            self.hir
                .arenas
                .scopes
                .get(last.output_scope)
                .bindings
                .clone()
        } else {
            Vec::new()
        };
        let columns = column_names(final_return(sq), &outputs, &self.hir);
        Ok(Branch {
            unit: index,
            parts,
            columns,
            outputs,
            returns,
        })
    }
}

impl Query {
    /// Parses and analyzes `text`.
    ///
    /// `text` can hold several statements separated by `;`. Each statement
    /// can join several queries with `UNION` or `UNION ALL`.
    ///
    /// # Errors
    ///
    /// - [`CypherError::ParseError`] if `text` is not valid Cypher syntax.
    /// - [`CypherError::InvalidQuery`] if the semantic analysis rejects the
    ///   query, for example for an unresolved variable or an unknown function
    ///   signature.
    /// - [`CypherError::Unsupported`] if the query uses a feature that this
    ///   crate does not execute: a function it does not implement, `EXPLAIN`,
    ///   `PROFILE`, braced queries, `NEXT`, `WHEN`, procedure calls,
    ///   `CALL { … } IN TRANSACTIONS`, `SHOW`, or schema and admin commands.
    pub fn new(text: &str) -> Result<Self, CypherError> {
        let cst = decypher::parse_cst(text);
        let ast = decypher::parse(cst).map_err(|e| CypherError::ParseError(e.to_string()))?;
        let config = LowerConfig { catalog: catalog() };
        let hir = decypher::hir::lower::lower(&ast, &config)
            .map_err(|d| CypherError::InvalidQuery(d.to_string()))?;

        let mut units = vec![Unit::new(hir)?];
        let mut statements = Vec::new();
        let mut next_part = 0;
        for statement in &ast.statements {
            let (single, unions) = statement_queries(statement)?;
            let statement = if unions.is_empty() {
                plain_statement(&units[0], &mut next_part, single)?
            } else {
                union_statement(&mut units, &mut next_part, single, unions)?
            };
            statements.push(statement);
        }

        if next_part != units[0].hir.parts.len() {
            return Err(mismatch());
        }
        prepare_subqueries(&mut units)?;

        let read_only = !units
            .iter()
            .flat_map(|u| &u.hir.parts)
            .any(|p| p.operations.iter().any(mutates));
        Ok(Self {
            units,
            statements,
            read_only,
        })
    }

    /// Whether the query only reads the graph: `false` if any clause can change it.
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The names of the parameters the query uses (without `$`).
    pub fn parameters(&self) -> impl Iterator<Item = &str> {
        let mut names: Vec<&str> = self
            .units
            .iter()
            .flat_map(|u| u.parameters.iter().map(String::as_str))
            .collect();
        names.sort_unstable();
        names.dedup();
        names.into_iter()
    }
}

impl std::str::FromStr for Query {
    type Err = CypherError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::new(s)
    }
}

/// The function catalog for the strict lowering, with this crate's
/// additions and changes to decypher's default catalog.
fn catalog() -> Catalog {
    let mut catalog = Catalog::default();
    catalog.set_strict(true);
    // Not in Neo4j 5's catalog, which decypher follows, but supported here.
    catalog
        .register_aggregate("var")
        .register_aggregate("varP")
        // Neo4j truncates a float precision; decypher wants an integer.
        .register_function(
            "round",
            Signature::new(&[ValueTypes::NUMBER, ValueTypes::NUMBER, ValueTypes::STRING])
                .optional(2)
                .returns(ValueTypes::FLOAT),
        )
        .register_function(
            "length",
            Signature::new(&[ValueTypes::PATH | ValueTypes::STRING | ValueTypes::LIST])
                .returns(ValueTypes::INTEGER),
        );
    catalog
}

/// The first single query of `statement` and the `UNION` branches that
/// follow it. The slice is empty for a statement without `UNION`.
///
/// # Errors
///
/// Returns [`CypherError::Unsupported`] for `EXPLAIN`, `PROFILE`, `NEXT`,
/// `WHEN`, procedure calls, `SHOW` and schema or admin commands.
fn statement_queries(statement: &AstStatement) -> Result<(&SingleQuery, &[Union]), CypherError> {
    // `EXPLAIN` must not run the query, and `PROFILE` would need a plan.
    if statement
        .options
        .iter()
        .any(|o| matches!(o, QueryOption::Explain | QueryOption::Profile))
    {
        return Err(CypherError::Unsupported("EXPLAIN and PROFILE".into()));
    }

    match &statement.body {
        QueryBody::SingleQuery(sq) => Ok((sq, &[][..])),
        QueryBody::Composite(ns) => match &ns.parts[..] {
            [RegularQuery::Union(u)] => Ok((&u.single_query, &u.unions[..])),
            // Lowering already rejects `WHEN` and local definitions.
            _ => Err(CypherError::Unsupported("NEXT and WHEN".into())),
        },
        QueryBody::Standalone(_) => Err(CypherError::Unsupported("procedure calls".into())),
        QueryBody::Show(_) => Err(CypherError::Unsupported("SHOW commands".into())),
        _ => Err(CypherError::Unsupported("schema and admin commands".into())),
    }
}

/// The number of HIR parts that the lowering makes from `single`.
fn part_count(single: &SingleQuery) -> usize {
    match &single.kind {
        // `Unit::branch` rejects braced queries.
        SingleQueryKind::SinglePart(_) | SingleQueryKind::Block(_) => 1,
        SingleQueryKind::MultiPart(mp) => mp.parts.len() + 1,
    }
}

/// The statement for `single`, a query without `UNION`. Its parts start at
/// `next_part` in the main unit; `next_part` moves past them.
///
/// # Errors
///
/// Returns the errors of [`Unit::branch`].
fn plain_statement(
    main: &Unit,
    next_part: &mut usize,
    single: &SingleQuery,
) -> Result<Statement, CypherError> {
    let count = part_count(single);
    let parts = *next_part..*next_part + count;
    *next_part += count;
    let branch = main.branch(0, parts, single)?;

    Ok(Statement {
        branches: vec![branch],
        distinct: false,
    })
}

/// The statement for `single` joined with `unions`.
///
/// A union is one part of the main unit, at `next_part`, that holds the
/// branches as queries of their own. This function moves the branches out:
/// each becomes a unit of its own, and the read-only check scans those
/// units. `next_part` moves past the union part.
///
/// # Errors
///
/// Returns [`CypherError::InvalidQuery`] if the HIR does not line up with
/// the AST, and the errors of [`Unit::new`] and [`Unit::branch`].
fn union_statement(
    units: &mut Vec<Unit>,
    next_part: &mut usize,
    single: &SingleQuery,
    unions: &[Union],
) -> Result<Statement, CypherError> {
    let Some(Operation::Union(union)) = units[0]
        .hir
        .parts
        .get_mut(*next_part)
        .and_then(|p| p.operations.first_mut())
    else {
        return Err(mismatch());
    };
    let (branch_hirs, distinct) = (std::mem::take(&mut union.branches), union.distinct);
    *next_part += 1;
    if branch_hirs.len() != unions.len() + 1 {
        return Err(mismatch());
    }

    let singles = std::iter::once(single).chain(unions.iter().map(|u| &u.single_query));
    let mut branches = Vec::new();
    for (sq, hir) in singles.zip(branch_hirs) {
        let parts = 0..hir.parts.len();
        units.push(Unit::new(hir)?);
        let index = units.len() - 1;
        branches.push(units[index].branch(index, parts, sq)?);
    }

    Ok(Statement { branches, distinct })
}

/// Moves the body of every subquery of `units` into units of its own, and
/// records it in the [`Unit::subqueries`] of the unit that holds it. Bodies
/// that hold subqueries are handled the same way when the loop reaches them.
///
/// # Errors
///
/// Returns [`CypherError::Unsupported`] for `CALL { … } IN TRANSACTIONS`,
/// and the errors of [`Unit::new`].
fn prepare_subqueries(units: &mut Vec<Unit>) -> Result<(), CypherError> {
    let mut index = 0;
    while index < units.len() {
        for (key, hir, imported) in take_subqueries(&mut units[index].hir)? {
            let statement = subquery_statement(units, hir)?;
            let seeds = statement
                .branches
                .iter()
                .map(|b| seeds(&units[index].hir, &units[b.unit].hir, &imported))
                .collect();
            units[index]
                .subqueries
                .insert(key, Subquery { statement, seeds });
        }

        index += 1;
    }

    Ok(())
}

/// Pairs each `imported` binding of `outer` with the binding of the same
/// name in the subquery body `inner`. The lowering binds the imported names
/// first, so the first binding of a name is the imported one.
fn seeds(
    outer: &HirQuery,
    inner: &HirQuery,
    imported: &[BindingId],
) -> Vec<(BindingId, BindingId)> {
    imported
        .iter()
        .filter_map(|&id| {
            let name = &outer.arenas.bindings.get(id).name;
            inner
                .arenas
                .bindings
                .iter()
                .find(|(_, b)| b.name == *name)
                .map(|(inner_id, _)| (id, inner_id))
        })
        .collect()
}

/// Takes the body of every subquery out of `hir`, with its key and its
/// imported bindings. An empty query takes the place of each body.
///
/// # Errors
///
/// Returns [`CypherError::Unsupported`] for `CALL { … } IN TRANSACTIONS`.
fn take_subqueries(
    hir: &mut HirQuery,
) -> Result<Vec<(SubqueryKey, HirQuery, Vec<BindingId>)>, CypherError> {
    let empty = || HirQuery {
        arenas: HirArenas::default(),
        parts: Vec::new(),
        diagnostics: Vec::new(),
    };
    let mut found = Vec::new();
    let ids: Vec<ExprId> = hir.arenas.expressions.iter().map(|(id, _)| id).collect();
    for id in ids {
        let (query, imported) = match &mut hir.arenas.expressions.get_mut(id).kind {
            ExprKind::ExistsSubquery(s) => (&mut s.query, &s.imported_bindings),
            ExprKind::CountSubquery(s) => (&mut s.query, &s.imported_bindings),
            ExprKind::CollectSubquery(s) => (&mut s.query, &s.imported_bindings),
            _ => continue,
        };
        let imported = imported.clone();
        found.push((
            SubqueryKey::Expr(id),
            std::mem::replace(&mut **query, empty()),
            imported,
        ));
    }

    for (part, query_part) in hir.parts.iter_mut().enumerate() {
        for (op, operation) in query_part.operations.iter_mut().enumerate() {
            let Operation::CallSubquery(call) = operation else {
                continue;
            };
            if call.in_transactions.is_some() {
                return Err(CypherError::Unsupported(
                    "CALL { … } IN TRANSACTIONS".into(),
                ));
            }
            let body = std::mem::replace(&mut *call.query, empty());
            found.push((
                SubqueryKey::Call { part, op },
                body,
                call.imported_bindings.clone(),
            ));
        }
    }

    Ok(found)
}

/// The statement for a subquery body: one branch over all its parts, or
/// one unit per branch when the body is a `UNION`. The new units are added
/// to `units`.
///
/// # Errors
///
/// Returns the errors of [`Unit::new`].
fn subquery_statement(units: &mut Vec<Unit>, mut hir: HirQuery) -> Result<Statement, CypherError> {
    let union = match hir.parts.first_mut().and_then(|p| p.operations.first_mut()) {
        Some(Operation::Union(union)) => {
            Some((std::mem::take(&mut union.branches), union.distinct))
        }
        _ => None,
    };
    let (bodies, distinct) = union.unwrap_or_else(|| (vec![hir], false));
    let mut branches = Vec::with_capacity(bodies.len());
    for body in bodies {
        units.push(Unit::new(body)?);
        let index = units.len() - 1;
        branches.push(units[index].subquery_branch(index));
    }

    Ok(Statement { branches, distinct })
}

/// Whether `op` changes the graph. Looks into the operations of `FOREACH`
/// and into every `UNION` branch.
fn mutates(op: &Operation) -> bool {
    match op {
        Operation::Create(_)
        | Operation::Merge(_)
        | Operation::Set(_)
        | Operation::Remove(_)
        | Operation::Delete(_) => true,
        Operation::Foreach(f) => f.operations.iter().any(mutates),
        Operation::Union(u) => u
            .branches
            .iter()
            .flat_map(|b| &b.parts)
            .any(|p| p.operations.iter().any(mutates)),
        _ => false,
    }
}

/// Resolves every interned name once; ids are dense, starting at 0.
fn names(interner: &Interner<Id>) -> Vec<String> {
    (0..)
        .map_while(|i| interner.name_of(Id(i)).map(str::to_owned))
        .collect()
}

/// The `RETURN` clause that ends `sq`, if it has one. Braced queries give
/// `None`.
fn final_return(sq: &SingleQuery) -> Option<&Return> {
    let body = match &sq.kind {
        SingleQueryKind::SinglePart(sp) => &sp.body,
        SingleQueryKind::MultiPart(mp) => &mp.final_part.body,
        SingleQueryKind::Block(_) => return None,
    };
    match body {
        SinglePartBody::Return(r) => Some(r),
        _ => None,
    }
}

/// Column names: the binding names of variables passed through by `*`
/// (sorted by the lowering), then each item's alias, variable name, or
/// expression text exactly as written (`count(*)`, `n.name`).
fn column_names(ret: Option<&Return>, outputs: &[BindingId], hir: &HirQuery) -> Vec<String> {
    let items = ret.map_or(&[][..], |r| &r.items[..]);
    let star = outputs.len().saturating_sub(items.len());
    let mut columns: Vec<String> = outputs[..star]
        .iter()
        .map(|&b| hir.arenas.bindings.get(b).name.clone())
        .collect();
    columns.extend(items.iter().map(|item| item.column().0));
    columns.truncate(outputs.len());
    columns
}

impl Query {
    /// Runs the query against `graph`. Fails if the query would modify the
    /// graph; use [`Query::execute_mut`] for those.
    ///
    /// # Errors
    ///
    /// - [`CypherError::InvalidQuery`] if the query can modify the graph, if
    ///   `params` has no value for a parameter of the query, or if the query
    ///   misuses an aggregate function.
    /// - [`CypherError::TypeMismatch`] if an operator or function gets a value
    ///   of the wrong type.
    /// - [`CypherError::DivisionByZero`] if the query divides an integer by
    ///   zero, or takes an integer modulo zero.
    /// - [`CypherError::RuntimeError`] if a function gets an invalid argument
    ///   or an integer arithmetic overflows.
    /// - [`CypherError::Unsupported`] if the query evaluates an expression
    ///   that this crate does not implement, for example `IS BEFORE`.
    pub fn execute<G: crate::CypherGraph>(
        &self,
        graph: &G,
        params: &crate::Parameters,
    ) -> Result<crate::QueryResult, CypherError> {
        if !self.read_only {
            return Err(CypherError::InvalidQuery(
                "the query modifies the graph; use execute_mut / cypher_mut".into(),
            ));
        }
        crate::exec::Executor::run(self, crate::exec::ReadOnly(graph), params)
    }

    /// Runs the query against `graph`, applying its updates.
    ///
    /// If the query fails, the graph stays unchanged.
    ///
    /// # Errors
    ///
    /// Returns the errors of [`Query::execute`], except the error for a query
    /// that modifies the graph. Updates add these cases:
    ///
    /// - [`CypherError::InvalidQuery`] if a `SET`, `REMOVE` or `CREATE` target
    ///   is invalid, for example a relationship without exactly one type.
    /// - [`CypherError::RuntimeError`] if `MERGE` meets a `null` property
    ///   value, `DELETE` meets a node that still has relationships, or the
    ///   query uses an element that does not exist or that it deleted before.
    pub fn execute_mut<G: crate::CypherGraphMut>(
        &self,
        graph: &mut G,
        params: &crate::Parameters,
    ) -> Result<crate::QueryResult, CypherError> {
        crate::exec::Executor::run(self, crate::exec::ReadWrite::new(graph), params)
    }
}

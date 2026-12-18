//! Pattern matching by backtracking over one mutable row.

use std::collections::HashSet;
use std::rc::Rc;

use decypher::hir::pattern::{LabelExpr, PathMode, PathPattern, PathSelector};
use decypher::hir::{ExprId, ExprKind, GraphPattern, RelationshipDirection, RelationshipLength};
use petgraph::Direction;
use petgraph::graph::{EdgeIndex, NodeIndex};

use super::functions::{Function, Scalar};
use super::{Access, Executor, Result, Row};
use crate::element::{CypherEdge, CypherNode};
use crate::error::CypherError;
use crate::graph::CypherGraph;
use crate::value::{Path, Properties, Value};

/// What a pattern relationship matched.
#[derive(Debug, Clone)]
enum Hop {
    /// A single-hop relationship: its one edge.
    One(EdgeIndex),
    /// A variable-length relationship: its edges in pattern order (left to
    /// right).
    Many(Vec<EdgeIndex>),
}

/// The property map of a pattern element, such as `{id: 1}` in `(n {id: 1})`.
enum PropertyMap {
    /// Evaluated before the search: the expression reads no variable that
    /// the pattern binds.
    Fixed(Properties),
    /// Reads a variable that the pattern binds, such as `a.id` in
    /// `(a)-->(b {id: a.id})`. The search checks it when the whole pattern
    /// is bound.
    Deferred(ExprId),
}

/// What the variable of a pattern node holds before the search binds it.
#[derive(Clone, Copy)]
enum BoundNode {
    /// The pattern node has no variable, or its variable is unbound: any
    /// node can match.
    Unbound,
    /// The variable holds this node: only this node can match.
    Node(NodeIndex),
    /// The variable holds a value that is not a node: no node can match.
    Other,
}

impl BoundNode {
    /// Whether graph node `n` agrees with the binding.
    fn admits(self, n: NodeIndex) -> bool {
        match self {
            Self::Unbound => true,
            Self::Node(bound) => bound == n,
            Self::Other => false,
        }
    }
}

/// A variable-length relationship to match, seen from the pattern node that
/// the search starts at.
#[derive(Clone, Copy)]
struct VarLength<'d> {
    /// The position of the relationship in the pattern.
    ri: usize,
    /// The position of the pattern node at the far end.
    end_pi: usize,
    /// Whether the search starts at the left end of the relationship.
    from_left: bool,
    /// The directions to follow from each node.
    dirs: &'d [Direction],
    /// The fewest edges a match has.
    min: usize,
    /// The most edges a match has; `None` for no upper bound.
    max: Option<usize>,
}

impl VarLength<'_> {
    /// Whether a match can have `len` edges.
    fn allows(&self, len: usize) -> bool {
        len >= self.min && self.max.is_none_or(|m| len <= m)
    }

    /// `edges` in pattern order, from a trail that runs from the start node.
    fn in_pattern_order(&self, mut edges: Vec<EdgeIndex>) -> Vec<EdgeIndex> {
        if !self.from_left {
            edges.reverse();
        }

        edges
    }
}

/// The state of one backtracking search for the matches of a pattern.
struct Search<'a, 'q, A: Access> {
    /// The executor that evaluates expressions and reads the graph.
    ex: &'a Executor<'q, A>,
    /// The pattern to match.
    pattern: &'a GraphPattern,
    /// The clause `WHERE` predicates, checked on each complete match.
    predicates: &'a [ExprId],
    /// The property map of each pattern node, by node position.
    node_props: Vec<PropertyMap>,
    /// The property map of each pattern relationship, by position.
    rel_props: Vec<PropertyMap>,
    /// The graph node of each pattern node, by position; `None` while
    /// unmatched.
    nodes: Vec<Option<NodeIndex>>,
    /// What each pattern relationship matched, by position; `None` while
    /// unmatched.
    hops: Vec<Option<Hop>>,
    /// Edges matched so far: a pattern uses each relationship at most once.
    used: Vec<EdgeIndex>,
    /// The most matches to find; the search stops at this count. `None`
    /// for all matches.
    limit: Option<usize>,
    /// The complete matches found so far. Each one is a copy of the input
    /// row with the pattern variables bound.
    out: Vec<Row>,
}

impl<A: Access> Executor<'_, A> {
    /// All extensions of `row` that match `pattern` and satisfy `predicates`;
    /// at most `limit` of them.
    pub(super) fn match_pattern(
        &self,
        pattern: &GraphPattern,
        row: &Row,
        predicates: &[ExprId],
        limit: Option<usize>,
    ) -> Result<Vec<Row>> {
        reject_unsupported(pattern)?;
        let node_props = pattern
            .nodes
            .iter()
            .map(|n| self.pattern_map(n.properties, row))
            .collect::<Result<Vec<_>>>()?;
        let rel_props = pattern
            .relationships
            .iter()
            .map(|r| self.pattern_map(r.properties, row))
            .collect::<Result<Vec<_>>>()?;
        let mut search = Search {
            ex: self,
            pattern,
            predicates,
            node_props,
            rel_props,
            nodes: vec![None; pattern.nodes.len()],
            hops: vec![None; pattern.relationships.len()],
            used: Vec::new(),
            limit,
            out: Vec::new(),
        };
        let mut row = row.clone();
        search.step(&mut row)?;
        Ok(search.out)
    }

    /// The property map `expr` of a pattern element: evaluated now when it is
    /// fixed for the whole search, deferred otherwise.
    fn pattern_map(&self, expr: Option<ExprId>, row: &Row) -> Result<PropertyMap> {
        match expr {
            Some(expr) if !self.is_fixed(expr, row) => Ok(PropertyMap::Deferred(expr)),
            _ => Ok(PropertyMap::Fixed(self.properties(expr, row)?)),
        }
    }

    /// Whether `expr` has the same value for every match of a pattern: it
    /// reads only literals, parameters and variables that `row` binds
    /// already, through operators and deterministic functions. Other
    /// expressions (`rand()`, comprehensions, subqueries) count as not fixed.
    pub(super) fn is_fixed(&self, expr: ExprId, row: &Row) -> bool {
        match &self.q().hir.arenas.expressions.get(expr).kind {
            ExprKind::Literal(_) | ExprKind::Parameter(_) => true,
            ExprKind::Binding(b) => row.get(b.0).is_some_and(Option::is_some),
            ExprKind::Property { base: e, .. }
            | ExprKind::Unary { expr: e, .. }
            | ExprKind::IsNull { operand: e, .. } => self.is_fixed(*e, row),
            ExprKind::Binary { left, right, .. } => self.all_fixed([*left, *right], row),
            ExprKind::In { lhs, rhs } => self.all_fixed([*lhs, *rhs], row),
            ExprKind::ListIndex { list, index } => self.all_fixed([*list, *index], row),
            ExprKind::ListSlice { list, start, end } => {
                self.all_fixed(std::iter::once(*list).chain(*start).chain(*end), row)
            }
            ExprKind::Comparison { left, operators } => self.all_fixed(
                std::iter::once(*left).chain(operators.iter().map(|(_, e)| *e)),
                row,
            ),
            ExprKind::List(items) => self.all_fixed(items.iter().copied(), row),
            ExprKind::Map(entries) => self.all_fixed(entries.iter().map(|(_, e)| *e), row),
            ExprKind::Case(case) => self.all_fixed(
                case.scrutinee
                    .into_iter()
                    .chain(case.alternatives.iter().flat_map(|a| [a.when, a.then]))
                    .chain(case.default),
                row,
            ),
            ExprKind::FunctionCall { function, args, .. } => {
                let deterministic = !matches!(
                    self.q().functions[function.0],
                    Function::Scalar(Scalar::Rand | Scalar::RandomUuid) | Function::Aggregate(_)
                );
                deterministic && self.all_fixed(args.iter().copied(), row)
            }
            _ => false,
        }
    }

    /// Whether every expression of `exprs` is fixed (see
    /// [`Executor::is_fixed`]).
    fn all_fixed(&self, exprs: impl IntoIterator<Item = ExprId>, row: &Row) -> bool {
        exprs.into_iter().all(|e| self.is_fixed(e, row))
    }

    /// Matches of a single-chain pattern with its whole path bound to `path`,
    /// as in `[p = (a)-->(b) | p]`.
    pub(super) fn match_path(
        &self,
        pattern: &GraphPattern,
        path: Option<decypher::hir::BindingId>,
        row: &Row,
    ) -> Result<Vec<Row>> {
        let Some(binding) = path else {
            return self.match_pattern(pattern, row, &[], None);
        };
        let mut pattern = pattern.clone();
        pattern.paths.push(PathPattern {
            binding: Some(binding),
            subpath_binding: None,
            selector: PathSelector::All,
            mode: None,
            nodes: (0..pattern.nodes.len()).collect(),
            relationships: (0..pattern.relationships.len()).collect(),
            quantified: Vec::new(),
        });
        self.match_pattern(&pattern, row, &[], None)
    }

    /// Whether `node` satisfies a label expression.
    pub(super) fn label_expr_matches(
        &self,
        expr: &LabelExpr,
        has: &dyn Fn(&str) -> bool,
        any: bool,
        for_types: bool,
        row: &Row,
    ) -> Result<bool> {
        Ok(match expr {
            LabelExpr::Name(id) => has(if for_types {
                &self.q().rel_types[id.0]
            } else {
                &self.q().labels[id.0]
            }),
            LabelExpr::Wildcard => any,
            // `$(…)` / `$all(…)` needs every listed label or type, so a list
            // of two types matches no relationship; `$any(…)` needs one.
            LabelExpr::Dynamic(e) => self.dynamic_labels_match(*e, has, true, row)?,
            LabelExpr::DynamicAny(e) => self.dynamic_labels_match(*e, has, false, row)?,
            LabelExpr::Or(a, b) => {
                self.label_expr_matches(a, has, any, for_types, row)?
                    || self.label_expr_matches(b, has, any, for_types, row)?
            }
            LabelExpr::And(a, b) => {
                self.label_expr_matches(a, has, any, for_types, row)?
                    && self.label_expr_matches(b, has, any, for_types, row)?
            }
            LabelExpr::Not(a) => !self.label_expr_matches(a, has, any, for_types, row)?,
        })
    }

    /// Whether the labels `expr` evaluates to (a string or a list of them)
    /// are all (`all`) or any of them present. A `null` label, or a `null`
    /// in a label list, matches nothing.
    fn dynamic_labels_match(
        &self,
        expr: ExprId,
        has: &dyn Fn(&str) -> bool,
        all: bool,
        row: &Row,
    ) -> Result<bool> {
        let not_a_string = |other: &Value| {
            CypherError::TypeMismatch(format!(
                "a dynamic label must be a string, got {}",
                other.type_name()
            ))
        };
        Ok(match self.eval(expr, row)? {
            Value::Null => false,
            Value::String(s) => has(&s),
            Value::List(items) if items.iter().any(Value::is_null) => false,
            Value::List(items) => {
                let mut names = items.iter().map(|v| match v {
                    Value::String(s) => Ok(has(s)),
                    other => Err(not_a_string(other)),
                });
                if all {
                    names.try_fold(true, |acc, r| r.map(|b| acc && b))?
                } else {
                    names.try_fold(false, |acc, r| r.map(|b| acc || b))?
                }
            }
            other => return Err(not_a_string(&other)),
        })
    }
}

/// Rejects pattern features the search does not implement, so that a query
/// using them fails instead of matching more than it says.
fn reject_unsupported(pattern: &GraphPattern) -> Result<()> {
    let feature = if !pattern.quantified.is_empty() {
        "quantified path patterns"
    } else if pattern
        .paths
        .iter()
        .any(|p| p.selector != PathSelector::All)
    {
        "path selectors (shortestPath, allShortestPaths, ANY, SHORTEST)"
    } else if pattern
        .paths
        .iter()
        .any(|p| matches!(p.mode, Some(PathMode::Walk | PathMode::Acyclic)))
    {
        "path modes WALK and ACYCLIC"
    } else {
        return Ok(());
    };
    Err(CypherError::Unsupported(feature.into()))
}

/// The variables a pattern part binds to its whole path.
fn path_bindings(path: &PathPattern) -> impl Iterator<Item = decypher::hir::BindingId> {
    path.binding.into_iter().chain(path.subpath_binding)
}

/// `row` with every variable the pattern would have bound set to `null`, as
/// `OPTIONAL MATCH` does when nothing matches.
pub(super) fn null_unbound(pattern: &GraphPattern, mut row: Row) -> Row {
    let bindings = pattern
        .nodes
        .iter()
        .filter_map(|n| n.binding)
        .chain(pattern.relationships.iter().filter_map(|r| r.binding))
        .chain(pattern.paths.iter().flat_map(path_bindings));
    for b in bindings {
        row[b.0].get_or_insert_with(|| Rc::new(Value::Null));
    }
    row
}

/// Whether an element has every property of `expected` with an equal value.
/// `get` reads a property of the element. A `null` in `expected` never
/// matches, as in Cypher.
fn props_match<'v>(expected: &Properties, get: impl Fn(&str) -> Option<&'v Value>) -> bool {
    expected
        .iter()
        .all(|(k, v)| get(k).is_some_and(|actual| actual.cypher_eq(v) == Some(true)))
}

impl<A: Access> Search<'_, '_, A> {
    /// Whether the search has found `limit` matches.
    fn done(&self) -> bool {
        self.limit.is_some_and(|l| self.out.len() >= l)
    }

    /// One recursion step of the backtracking search.
    ///
    /// The step expands an unmatched relationship next to a matched node.
    /// Without one, it matches a new pattern node, and prefers nodes that
    /// `row` binds already. When all is matched, it calls
    /// [`Search::finish`]. Each step restores `row` and the search state
    /// before it returns.
    fn step(&mut self, row: &mut Row) -> Result<()> {
        if self.done() {
            return Ok(());
        }
        // Expand a relationship next to a matched node, if any.
        let next_rel = (0..self.hops.len()).find(|&i| {
            let r = &self.pattern.relationships[i];
            self.hops[i].is_none()
                && (self.nodes[r.left].is_some() || self.nodes[r.right].is_some())
        });
        if let Some(ri) = next_rel {
            return self.expand(ri, row);
        }
        // Otherwise start a new component, preferring nodes already bound.
        let next_node = (0..self.nodes.len())
            .filter(|&i| self.nodes[i].is_none())
            .min_by_key(|&i| {
                let bound = self.pattern.nodes[i]
                    .binding
                    .is_some_and(|b| row[b.0].is_some());
                !bound
            });
        if let Some(ni) = next_node {
            let candidates: Vec<NodeIndex> = match self.bound_node(ni, row) {
                BoundNode::Node(n) => vec![n],
                BoundNode::Other => return Ok(()),
                BoundNode::Unbound => self
                    .ex
                    .graph()
                    .node_ids()
                    .filter(|&n| self.ex.node_alive(n))
                    .collect(),
            };
            for n in candidates {
                if self.node_ok(ni, n, row)? {
                    let saved = self.assign_node(ni, n, row);
                    self.step(row)?;
                    self.unassign_node(ni, saved, row);
                    if self.done() {
                        break;
                    }
                }
            }
            return Ok(());
        }
        self.finish(row)
    }

    /// What the variable of pattern node `ni` is already bound to in `row`.
    fn bound_node(&self, ni: usize, row: &Row) -> BoundNode {
        let Some(b) = self.pattern.nodes[ni].binding else {
            return BoundNode::Unbound;
        };
        match row[b.0].as_deref() {
            None => BoundNode::Unbound,
            Some(Value::Node(n)) => BoundNode::Node(*n),
            Some(_) => BoundNode::Other,
        }
    }

    /// Whether graph node `n` can match pattern node `ni`: it is alive,
    /// agrees with an earlier match or binding, and has the labels, label
    /// expression and fixed properties of the pattern node.
    fn node_ok(&self, ni: usize, n: NodeIndex, row: &Row) -> Result<bool> {
        if !self.ex.node_alive(n) {
            return Ok(false);
        }
        if let Some(existing) = self.nodes[ni] {
            return Ok(existing == n);
        }
        if !self.bound_node(ni, row).admits(n) {
            return Ok(false);
        }
        let Some(weight) = self.ex.graph().node(n) else {
            return Ok(false);
        };
        let p = &self.pattern.nodes[ni];
        if !p
            .labels
            .iter()
            .all(|l| weight.has_label(&self.ex.q().labels[l.0]))
        {
            return Ok(false);
        }
        if let Some(expr) = &p.label_expression {
            let any = weight.labels().next().is_some();
            if !self
                .ex
                .label_expr_matches(expr, &|l| weight.has_label(l), any, false, row)?
            {
                return Ok(false);
            }
        }
        Ok(match &self.node_props[ni] {
            PropertyMap::Fixed(expected) => props_match(expected, |k| weight.property(k)),
            PropertyMap::Deferred(_) => true,
        })
    }

    /// Whether edge `e` can match pattern relationship `ri`: it is alive, no
    /// other part of the match uses it, and it has a type and the fixed
    /// properties of the pattern relationship.
    fn edge_ok(&self, ri: usize, e: EdgeIndex, row: &Row) -> Result<bool> {
        if !self.ex.edge_alive(e) || self.used.contains(&e) {
            return Ok(false);
        }
        let Some(weight) = self.ex.graph().edge(e) else {
            return Ok(false);
        };
        let p = &self.pattern.relationships[ri];
        if !p.types.is_empty()
            && !p
                .types
                .iter()
                .any(|t| weight.rel_type() == self.ex.q().rel_types[t.0])
        {
            return Ok(false);
        }
        if let Some(expr) = &p.type_expression {
            let ty = weight.rel_type();
            if !self
                .ex
                .label_expr_matches(expr, &|t| t == ty, true, true, row)?
            {
                return Ok(false);
            }
        }
        Ok(match &self.rel_props[ri] {
            PropertyMap::Fixed(expected) => props_match(expected, |k| weight.property(k)),
            PropertyMap::Deferred(_) => true,
        })
    }

    /// Matches pattern node `ni` to `n` and binds its variable in `row`.
    /// Returns the old slot value for [`Search::unassign_node`]; `None` when
    /// the slot was unbound or the pattern node has no variable.
    fn assign_node(&mut self, ni: usize, n: NodeIndex, row: &mut Row) -> Option<Rc<Value>> {
        self.nodes[ni] = Some(n);
        let b = self.pattern.nodes[ni].binding?;
        row[b.0].replace(Rc::new(Value::Node(n)))
    }

    /// Reverts [`Search::assign_node`]: unmatches pattern node `ni` and
    /// restores the `saved` slot value in `row`.
    ///
    /// Only a pattern node with a variable restores its slot, so a `None`
    /// from a node without a variable changes nothing.
    fn unassign_node(&mut self, ni: usize, saved: Option<Rc<Value>>, row: &mut Row) {
        self.nodes[ni] = None;
        if let Some(b) = self.pattern.nodes[ni].binding {
            row[b.0] = saved;
        }
    }

    /// The directions to follow from the pattern's `left` (or `right`) node.
    fn directions(dir: RelationshipDirection, from_left: bool) -> &'static [Direction] {
        use RelationshipDirection as D;
        match (dir, from_left) {
            (D::LeftToRight, true) | (D::RightToLeft, false) => &[Direction::Outgoing],
            (D::LeftToRight, false) | (D::RightToLeft, true) => &[Direction::Incoming],
            (D::Undirected | D::Both, _) => &[Direction::Outgoing, Direction::Incoming],
        }
    }

    /// Edges from `node` in `dirs`; a self-loop is reported once.
    fn edges_from(&self, node: NodeIndex, dirs: &[Direction]) -> Vec<(EdgeIndex, NodeIndex)> {
        let graph = self.ex.graph();
        let mut out = Vec::new();
        for &d in dirs {
            for (e, other) in graph.edges_of(node, d) {
                if d == Direction::Incoming && dirs.len() == 2 && other == node {
                    continue;
                }
                out.push((e, other));
            }
        }
        out
    }

    /// Matches pattern relationship `ri` from its matched end node, and
    /// continues the search for each match. A relationship variable that an
    /// earlier clause bound restricts the match to that relationship.
    ///
    /// # Panics
    ///
    /// Panics when neither end node of `ri` is matched. [`Search::step`]
    /// only expands a relationship next to a matched node.
    fn expand(&mut self, ri: usize, row: &mut Row) -> Result<()> {
        let rel = &self.pattern.relationships[ri];
        let from_left = self.nodes[rel.left].is_some();
        let (start_pi, end_pi) = if from_left {
            (rel.left, rel.right)
        } else {
            (rel.right, rel.left)
        };
        let start = self.nodes[start_pi].expect("expanded from a matched node");
        let dirs = Self::directions(rel.direction, from_left);
        // A relationship variable bound by an earlier clause.
        let bound_edge = rel.binding.and_then(|b| row[b.0].as_deref().cloned());

        match rel.length {
            RelationshipLength::Single => {
                for (e, other) in self.edges_from(start, dirs) {
                    if let Some(bound) = &bound_edge
                        && *bound != Value::Relationship(e)
                    {
                        continue;
                    }
                    if !self.edge_ok(ri, e, row)? || !self.node_ok(end_pi, other, row)? {
                        continue;
                    }
                    self.with_hop(ri, Hop::One(e), &[e], end_pi, other, row)?;
                    if self.done() {
                        break;
                    }
                }
                Ok(())
            }
            RelationshipLength::Variable { min, max } => {
                let leg = VarLength {
                    ri,
                    end_pi,
                    from_left,
                    dirs,
                    // Saturates: no path is longer than usize::MAX.
                    min: usize::try_from(min.unwrap_or(1)).unwrap_or(usize::MAX),
                    max: max.map(|m| usize::try_from(m).unwrap_or(usize::MAX)),
                };
                match bound_edge {
                    Some(bound) => self.follow(leg, start, bound, row),
                    None => self.walk(leg, start, row),
                }
            }
        }
    }

    /// Matches a variable-length relationship bound by an earlier clause: its
    /// edges, in pattern order, must form a walk from `start`.
    fn follow(
        &mut self,
        leg: VarLength<'_>,
        start: NodeIndex,
        bound: Value,
        row: &mut Row,
    ) -> Result<()> {
        // Only a list of relationships within the pattern's length bounds
        // can match; anything else (including `null`) matches nothing.
        let Value::List(items) = bound else {
            return Ok(());
        };
        if !leg.allows(items.len()) {
            return Ok(());
        }
        let mut edges = Vec::with_capacity(items.len());
        for item in items {
            match item {
                Value::Relationship(e) => edges.push(e),
                _ => return Ok(()),
            }
        }
        // The pattern order reversed is the order from the start node.
        let walk = leg.in_pattern_order(edges.clone());
        let mut at = start;
        for &e in &walk {
            let Some((_, next)) = self
                .edges_from(at, leg.dirs)
                .into_iter()
                .find(|(x, _)| *x == e)
            else {
                return Ok(());
            };
            if !self.edge_ok(leg.ri, e, row)? {
                return Ok(());
            }
            at = next;
        }
        if self.node_ok(leg.end_pi, at, row)? {
            self.with_hop(leg.ri, Hop::Many(edges), &walk, leg.end_pi, at, row)?;
        }
        Ok(())
    }

    /// Matches a variable-length relationship from `start`: every trail of
    /// `min..=max` distinct edges that ends at an acceptable node, in
    /// depth-first order.
    ///
    /// The search keeps an explicit stack, so a long trail (a chain of many
    /// thousand edges) cannot overflow the call stack.
    fn walk(&mut self, leg: VarLength<'_>, start: NodeIndex, row: &mut Row) -> Result<()> {
        let mut trail: Vec<EdgeIndex> = Vec::new();
        let mut on_trail: HashSet<EdgeIndex> = HashSet::new();
        // `frames[d]` holds the edges still to try from the node at trail
        // length `d`, so `frames.len() == trail.len() + 1`.
        let mut frames: Vec<std::vec::IntoIter<(EdgeIndex, NodeIndex)>> = Vec::new();
        let mut at = start;
        loop {
            if trail.len() >= leg.min && self.node_ok(leg.end_pi, at, row)? {
                let edges = leg.in_pattern_order(trail.clone());
                self.with_hop(leg.ri, Hop::Many(edges), &trail, leg.end_pi, at, row)?;
            }

            if self.done() {
                return Ok(());
            }

            let at_max = leg.max.is_some_and(|m| trail.len() >= m);
            let next = if at_max {
                Vec::new()
            } else {
                self.edges_from(at, leg.dirs)
            };
            frames.push(next.into_iter());
            let Some(next) = self.next_step(leg.ri, &mut frames, &mut trail, &mut on_trail, row)?
            else {
                return Ok(());
            };
            at = next;
        }
    }

    /// Moves the walk one edge deeper: the next untried edge of the deepest
    /// frame that is not on the trail and matches the pattern. Exhausted
    /// frames are dropped with the edge that led to them. `None` when no
    /// frame has an edge left.
    fn next_step(
        &self,
        ri: usize,
        frames: &mut Vec<std::vec::IntoIter<(EdgeIndex, NodeIndex)>>,
        trail: &mut Vec<EdgeIndex>,
        on_trail: &mut HashSet<EdgeIndex>,
        row: &Row,
    ) -> Result<Option<NodeIndex>> {
        while let Some(frame) = frames.last_mut() {
            let Some((e, next)) = frame.next() else {
                frames.pop();
                if let Some(e) = trail.pop() {
                    on_trail.remove(&e);
                }
                continue;
            };
            if on_trail.contains(&e) || !self.edge_ok(ri, e, row)? {
                continue;
            }

            trail.push(e);
            on_trail.insert(e);
            return Ok(Some(next));
        }

        Ok(None)
    }

    /// Binds relationship `ri` and its far node, then continues the search.
    fn with_hop(
        &mut self,
        ri: usize,
        hop: Hop,
        edges: &[EdgeIndex],
        end_pi: usize,
        end: NodeIndex,
        row: &mut Row,
    ) -> Result<()> {
        let rel_value = match &hop {
            Hop::One(e) => Value::Relationship(*e),
            Hop::Many(es) => Value::List(es.iter().map(|&e| Value::Relationship(e)).collect()),
        };
        let binding = self.pattern.relationships[ri].binding;
        let saved_rel = binding.map(|b| row[b.0].replace(Rc::new(rel_value)));
        let used_before = self.used.len();
        self.used.extend_from_slice(edges);
        self.hops[ri] = Some(hop);
        let node_was_set = self.nodes[end_pi].is_some();
        let saved_node = if node_was_set {
            None
        } else {
            Some(self.assign_node(end_pi, end, row))
        };

        let result = self.step(row);

        if let Some(saved) = saved_node {
            self.unassign_node(end_pi, saved, row);
        }
        self.hops[ri] = None;
        self.used.truncate(used_before);
        if let (Some(b), Some(old)) = (binding, saved_rel) {
            row[b.0] = old;
        }
        result
    }

    /// Binds path variables, checks the inline and clause `WHERE`s, and
    /// emits a copy of the row; the row is only copied once it matched.
    fn finish(&mut self, row: &mut Row) -> Result<()> {
        let mut saved = Vec::new();
        for path in &self.pattern.paths {
            for binding in path_bindings(path) {
                let value = Some(Rc::new(Value::Path(self.path(path)?)));
                saved.push((binding.0, std::mem::replace(&mut row[binding.0], value)));
            }
        }
        if self.deferred_maps_match(row)? && self.predicates_hold(row)? {
            self.out.push(row.clone());
        }

        for (slot, old) in saved.into_iter().rev() {
            row[slot] = old;
        }
        Ok(())
    }

    /// Whether every matched element has the properties of its deferred
    /// property map, evaluated on the complete match in `row`.
    fn deferred_maps_match(&self, row: &Row) -> Result<bool> {
        let graph = self.ex.graph();
        for (ni, map) in self.node_props.iter().enumerate() {
            let PropertyMap::Deferred(expr) = map else {
                continue;
            };
            let expected = self.ex.properties(Some(*expr), row)?;
            let weight = self.nodes[ni].and_then(|n| graph.node(n));
            if !weight.is_some_and(|w| props_match(&expected, |k| w.property(k))) {
                return Ok(false);
            }
        }

        for (ri, map) in self.rel_props.iter().enumerate() {
            let PropertyMap::Deferred(expr) = map else {
                continue;
            };
            let expected = self.ex.properties(Some(*expr), row)?;
            let edges = self.hop_edges(ri).unwrap_or_default();
            let matches = |e: &EdgeIndex| {
                graph
                    .edge(*e)
                    .is_some_and(|w| props_match(&expected, |k| w.property(k)))
            };
            if !edges.iter().all(matches) {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// Whether the inline `WHERE`s of the pattern and the clause `WHERE`
    /// hold. Inline predicates can name any variable of the pattern, so the
    /// search checks them on the complete match only.
    fn predicates_hold(&self, row: &Row) -> Result<bool> {
        let pattern = self.pattern;
        let predicates = pattern
            .nodes
            .iter()
            .filter_map(|n| n.predicate)
            .chain(pattern.relationships.iter().filter_map(|r| r.predicate))
            .chain(pattern.predicates.iter().copied())
            .chain(self.predicates.iter().copied());
        for p in predicates {
            if !self.ex.is_true(p, row)? {
                return Ok(false);
            }
        }

        Ok(true)
    }

    /// The edges that relationship `ri` matched, in pattern order; `None`
    /// while it is unmatched.
    fn hop_edges(&self, ri: usize) -> Option<&[EdgeIndex]> {
        match self.hops[ri].as_ref()? {
            Hop::One(e) => Some(std::slice::from_ref(e)),
            Hop::Many(es) => Some(es),
        }
    }

    /// Builds the path value of a path pattern from the current match: its
    /// nodes and relationships from left to right.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when the path has no node, a
    /// relationship of the path is not matched, or an edge has no end nodes.
    /// A complete match makes none of these occur.
    fn path(&self, binding: &PathPattern) -> Result<Path> {
        let graph = self.ex.graph();
        let first = binding
            .nodes
            .first()
            .and_then(|&i| self.nodes[i])
            .ok_or_else(|| CypherError::RuntimeError("empty path".into()))?;
        let mut path = Path {
            nodes: vec![first],
            relationships: Vec::new(),
        };
        let mut at = first;
        for &ri in &binding.relationships {
            let edges = self
                .hop_edges(ri)
                .ok_or_else(|| CypherError::RuntimeError("unmatched path step".into()))?;
            for &e in edges {
                let (s, t) = graph
                    .endpoints(e)
                    .ok_or_else(|| CypherError::RuntimeError("dangling relationship".into()))?;
                at = if s == at { t } else { s };
                path.relationships.push(e);
                path.nodes.push(at);
            }
        }
        Ok(path)
    }
}

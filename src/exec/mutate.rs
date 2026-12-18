//! Graph access for the executor, and the updating clauses.

use std::rc::Rc;

use decypher::hir::ops::{MergeOp, RemoveItem, SetItem};
use decypher::hir::pattern::LabelExpr;
use decypher::hir::{
    BindingId, ExprId, ExprKind, GraphPattern, NodePattern, RelationshipDirection,
    RelationshipPattern,
};
use petgraph::graph::{EdgeIndex, NodeIndex};

use super::{Executor, Result, Row, bound};
use crate::element::{CypherEdge, CypherEdgeMut, CypherNode, CypherNodeMut};
use crate::error::CypherError;
use crate::graph::{CypherGraph, CypherGraphMut};
use crate::prepared::Unit;
use crate::value::{Properties, Value};

/// A node or relationship being updated.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Element {
    /// A node of the graph.
    Node(NodeIndex),
    /// A relationship of the graph.
    Edge(EdgeIndex),
}

/// How the executor reaches the graph: read-only for [`Query::execute`],
/// read-write for [`Query::execute_mut`].
///
/// [`Query::execute`]: crate::Query::execute
/// [`Query::execute_mut`]: crate::Query::execute_mut
pub(crate) trait Access {
    /// The graph type that the executor reads.
    type G: CypherGraph;

    /// The graph, for reads.
    fn graph(&self) -> &Self::G;

    /// Adds a node with `labels` and `properties`. `variable` is the name of
    /// the pattern variable that binds the node, if any.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the access is read-only.
    fn create_node(
        &mut self,
        variable: Option<&str>,
        labels: Vec<String>,
        properties: Properties,
    ) -> Result<NodeIndex>;

    /// Adds a relationship of type `rel_type` from `source` to `target`.
    /// `variable` is the name of the pattern variable that binds it, if any.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the access is read-only.
    fn create_edge(
        &mut self,
        variable: Option<&str>,
        source: NodeIndex,
        target: NodeIndex,
        rel_type: String,
        properties: Properties,
    ) -> Result<EdgeIndex>;

    /// Sets the property `key` of `element` to `value`. The caller checks
    /// that `value` can be stored. A `null` value removes the property.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the access is read-only.
    /// Returns [`CypherError::RuntimeError`] when `element` does not exist.
    fn set_property(&mut self, element: Element, key: &str, value: Value) -> Result<()>;

    /// Removes all properties of `element`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the access is read-only.
    /// Returns [`CypherError::RuntimeError`] when `element` does not exist.
    fn clear_properties(&mut self, element: Element) -> Result<()>;

    /// Adds `label` to `node` when `present` is true, and removes it when
    /// `present` is false.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the access is read-only.
    /// Returns [`CypherError::RuntimeError`] when `node` does not exist.
    fn set_label(&mut self, node: NodeIndex, label: &str, present: bool) -> Result<()>;

    /// Removes `nodes` and `edges` from the graph, after the query has
    /// succeeded. The changes before it can no longer be rolled back.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the access is read-only.
    fn remove(&mut self, nodes: Vec<NodeIndex>, edges: Vec<EdgeIndex>) -> Result<()>;

    /// Reverts every change made so far, after a failed query.
    fn rollback(&mut self);
}

/// Read access: every change fails with [`CypherError::InvalidQuery`].
pub(crate) struct ReadOnly<'g, G>(
    /// The graph that the query reads.
    pub &'g G,
);

/// Write access that logs how to undo each change, so a query that fails
/// leaves the graph as it was.
pub(crate) struct ReadWrite<'g, G> {
    /// The graph that the query reads and changes.
    graph: &'g mut G,
    /// The inverse of each change since the start of the query, oldest
    /// first. [`Access::remove`] clears it.
    undo: Vec<Undo>,
}

impl<'g, G> ReadWrite<'g, G> {
    /// Write access to `graph`, with an empty undo log.
    pub(crate) fn new(graph: &'g mut G) -> Self {
        Self {
            graph,
            undo: Vec::new(),
        }
    }
}

/// The inverse of one change.
enum Undo {
    /// A created node: rollback removes it.
    Node(NodeIndex),
    /// A created relationship: rollback removes it.
    Edge(EdgeIndex),
    /// The old value of one property, or `None` when the property was not
    /// set.
    Property(Element, String, Option<Value>),
    /// All properties of an element before [`Access::clear_properties`].
    Properties(Element, Properties),
    /// The labels of a node before a label change, in their order.
    Labels(NodeIndex, Vec<String>),
}

/// The error of every change through [`ReadOnly`].
///
/// # Errors
///
/// Always returns [`CypherError::InvalidQuery`].
fn read_only<T>() -> Result<T> {
    Err(CypherError::InvalidQuery(
        "the query modifies the graph; run it with a mutable graph".into(),
    ))
}

impl<G: CypherGraph> Access for ReadOnly<'_, G> {
    type G = G;

    fn graph(&self) -> &G {
        self.0
    }

    fn create_node(&mut self, _: Option<&str>, _: Vec<String>, _: Properties) -> Result<NodeIndex> {
        read_only()
    }

    fn create_edge(
        &mut self,
        _: Option<&str>,
        _: NodeIndex,
        _: NodeIndex,
        _: String,
        _: Properties,
    ) -> Result<EdgeIndex> {
        read_only()
    }

    fn set_property(&mut self, _: Element, _: &str, _: Value) -> Result<()> {
        read_only()
    }

    fn clear_properties(&mut self, _: Element) -> Result<()> {
        read_only()
    }

    fn set_label(&mut self, _: NodeIndex, _: &str, _: bool) -> Result<()> {
        read_only()
    }

    fn remove(&mut self, _: Vec<NodeIndex>, _: Vec<EdgeIndex>) -> Result<()> {
        read_only()
    }

    fn rollback(&mut self) {}
}

/// The error for an element that is not in the graph.
fn missing(element: Element) -> CypherError {
    CypherError::RuntimeError(format!("{element:?} does not exist"))
}

impl<G: CypherGraphMut> ReadWrite<'_, G> {
    /// A copy of all properties of `element`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when `element` does not exist.
    fn properties_of(&self, element: Element) -> Result<Properties> {
        let collect = |it: &mut dyn Iterator<Item = (&str, &Value)>| -> Properties {
            it.map(|(k, v)| (k.to_owned(), v.clone())).collect()
        };
        match element {
            Element::Node(n) => self.graph.node(n).map(|w| collect(&mut w.properties())),
            Element::Edge(e) => self.graph.edge(e).map(|w| collect(&mut w.properties())),
        }
        .ok_or(missing(element))
    }

    /// The value of the property `key` of `element`; `None` when it is not
    /// set.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when `element` does not exist.
    fn property_of(&self, element: Element, key: &str) -> Result<Option<Value>> {
        match element {
            Element::Node(n) => self.graph.node(n).map(|w| w.property(key).cloned()),
            Element::Edge(e) => self.graph.edge(e).map(|w| w.property(key).cloned()),
        }
        .ok_or(missing(element))
    }

    /// Sets a property without an undo entry.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when `element` does not exist.
    fn write_property(&mut self, element: Element, key: &str, value: Value) -> Result<()> {
        match element {
            Element::Node(n) => self
                .graph
                .node_mut(n)
                .ok_or(missing(element))?
                .set_property(key, value),
            Element::Edge(e) => self
                .graph
                .edge_mut(e)
                .ok_or(missing(element))?
                .set_property(key, value),
        }
        Ok(())
    }

    /// Adds or removes a label without an undo entry.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when `node` does not exist.
    fn write_label(&mut self, node: NodeIndex, label: &str, present: bool) -> Result<()> {
        let weight = self
            .graph
            .node_mut(node)
            .ok_or(missing(Element::Node(node)))?;
        if present {
            weight.add_label(label);
        } else {
            weight.remove_label(label);
        }
        Ok(())
    }

    /// The labels of `node`, in their order.
    fn labels_of(&self, node: NodeIndex) -> Result<Vec<String>> {
        let weight = self.graph.node(node).ok_or(missing(Element::Node(node)))?;
        Ok(weight.labels().map(str::to_owned).collect())
    }

    /// Gives `node` exactly `labels`, in their order: [`CypherNodeMut`] only
    /// appends labels, so all current labels are removed first.
    fn restore_labels(&mut self, node: NodeIndex, labels: &[String]) -> Result<()> {
        for label in self.labels_of(node)? {
            self.write_label(node, &label, false)?;
        }

        for label in labels {
            self.write_label(node, label, true)?;
        }

        Ok(())
    }

    /// Removes all properties of `element` without an undo entry.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when `element` does not exist.
    fn write_clear(&mut self, element: Element) -> Result<()> {
        match element {
            Element::Node(n) => self
                .graph
                .node_mut(n)
                .ok_or(missing(element))?
                .clear_properties(),
            Element::Edge(e) => self
                .graph
                .edge_mut(e)
                .ok_or(missing(element))?
                .clear_properties(),
        }
        Ok(())
    }
}

impl<G: CypherGraphMut> Access for ReadWrite<'_, G> {
    type G = G;

    fn graph(&self) -> &G {
        self.graph
    }

    fn create_node(
        &mut self,
        variable: Option<&str>,
        labels: Vec<String>,
        properties: Properties,
    ) -> Result<NodeIndex> {
        let id = self
            .graph
            .add_node(G::Node::from_cypher(variable, labels, properties));
        self.undo.push(Undo::Node(id));
        Ok(id)
    }

    fn create_edge(
        &mut self,
        variable: Option<&str>,
        source: NodeIndex,
        target: NodeIndex,
        rel_type: String,
        properties: Properties,
    ) -> Result<EdgeIndex> {
        let id = self.graph.add_edge(
            source,
            target,
            G::Edge::from_cypher(variable, rel_type, properties),
        );
        self.undo.push(Undo::Edge(id));
        Ok(id)
    }

    fn set_property(&mut self, element: Element, key: &str, value: Value) -> Result<()> {
        let old = self.property_of(element, key)?;
        self.write_property(element, key, value)?;
        self.undo.push(Undo::Property(element, key.to_owned(), old));
        Ok(())
    }

    fn clear_properties(&mut self, element: Element) -> Result<()> {
        let old = self.properties_of(element)?;
        self.write_clear(element)?;
        self.undo.push(Undo::Properties(element, old));
        Ok(())
    }

    fn set_label(&mut self, node: NodeIndex, label: &str, present: bool) -> Result<()> {
        let before = self.labels_of(node)?;
        self.write_label(node, label, present)?;
        self.undo.push(Undo::Labels(node, before));
        Ok(())
    }

    fn remove(&mut self, nodes: Vec<NodeIndex>, edges: Vec<EdgeIndex>) -> Result<()> {
        self.graph.remove(nodes, edges);
        self.undo.clear();
        Ok(())
    }

    /// Undoes changes newest first. Deletions are only applied once the query
    /// has succeeded, so every element created by the query is still the
    /// newest of its kind when its creation is undone, and removing it moves
    /// no other element.
    fn rollback(&mut self) {
        while let Some(undo) = self.undo.pop() {
            // The elements were valid when logged; failures cannot occur.
            let _ = match undo {
                Undo::Node(n) => {
                    self.graph.remove(vec![n], Vec::new());
                    Ok(())
                }
                Undo::Edge(e) => {
                    self.graph.remove(Vec::new(), vec![e]);
                    Ok(())
                }
                Undo::Property(el, key, old) => {
                    self.write_property(el, &key, old.unwrap_or_default())
                }
                Undo::Properties(el, old) => self.write_clear(el).and_then(|()| {
                    old.into_iter()
                        .try_for_each(|(k, v)| self.write_property(el, &k, v))
                }),
                Undo::Labels(n, labels) => self.restore_labels(n, &labels),
            };
        }
    }
}

/// Checks that every value of a property map can be stored, dropping `null`s.
fn storable(properties: Properties) -> Result<Properties> {
    properties
        .into_iter()
        .filter(|(_, v)| !v.is_null())
        .map(|(k, v)| {
            if v.is_property_value() {
                Ok((k, v))
            } else {
                Err(CypherError::TypeMismatch(format!(
                    "property `{k}` cannot store a {}",
                    v.type_name()
                )))
            }
        })
        .collect()
}

/// Rejects a pattern that `CREATE` / `MERGE` cannot create, before
/// anything is matched or created.
///
/// A node can have static and dynamic (`$(expr)`) labels, joined by `:` or
/// `&`. A relationship needs one static type or one dynamic type. Other label
/// expressions (`:A|B`, `:!A`, `:%`, `:$any(…)`) do not name the labels to
/// create.
///
/// # Errors
///
/// Returns [`CypherError::InvalidQuery`] for a label expression that does
/// not name the labels to create, and for a relationship without exactly
/// one type.
pub(super) fn check_creatable(pattern: &GraphPattern) -> Result<()> {
    for node in &pattern.nodes {
        if let Some(expr) = &node.label_expression {
            creatable_labels(expr, &mut Vec::new())?;
        }
    }

    for rel in &pattern.relationships {
        let dynamic = matches!(rel.type_expression, Some(LabelExpr::Dynamic(_)));
        let one_type = match &rel.type_expression {
            None => rel.types.len() == 1,
            Some(_) => dynamic && rel.types.is_empty(),
        };
        if !one_type {
            return Err(one_type_error());
        }
    }

    Ok(())
}

/// The error for a created relationship without exactly one type.
fn one_type_error() -> CypherError {
    CypherError::InvalidQuery(
        "CREATE and MERGE need exactly one type for every relationship".into(),
    )
}

/// Collects the parts of a label expression that `CREATE` / `MERGE` can
/// create into `out`: static names and dynamic labels, joined by `&`.
///
/// # Errors
///
/// Returns [`CypherError::InvalidQuery`] for any other part.
fn creatable_labels<'e>(expr: &'e LabelExpr, out: &mut Vec<&'e LabelExpr>) -> Result<()> {
    match expr {
        LabelExpr::Name(_) | LabelExpr::Dynamic(_) => out.push(expr),
        LabelExpr::And(a, b) => {
            creatable_labels(a, out)?;
            creatable_labels(b, out)?;
        }
        LabelExpr::Or(..) | LabelExpr::Not(_) | LabelExpr::Wildcard | LabelExpr::DynamicAny(_) => {
            return Err(CypherError::InvalidQuery(
                "CREATE and MERGE accept only static and $(…) labels, joined by : or &".into(),
            ));
        }
    }

    Ok(())
}

/// Binds the named paths of a created pattern in `row`.
///
/// `nodes` and `rels` hold the elements of the pattern, in pattern order.
/// All bindings of one path share one value.
fn bind_created_paths(
    pattern: &GraphPattern,
    nodes: &[NodeIndex],
    rels: &[EdgeIndex],
    row: &mut Row,
) {
    for path in &pattern.paths {
        let value = Rc::new(Value::Path(crate::value::Path {
            nodes: path.nodes.iter().map(|&i| nodes[i]).collect(),
            relationships: path.relationships.iter().map(|&i| rels[i]).collect(),
        }));
        for binding in path.binding.into_iter().chain(path.subpath_binding) {
            row[binding.0] = Some(Rc::clone(&value));
        }
    }
}

/// The element that `SET` / `REMOVE` (`clause`) changes. `None` for
/// `null`: Cypher skips the item then.
///
/// # Errors
///
/// Returns [`CypherError::TypeMismatch`] when `value` is not a node, a
/// relationship or `null`.
fn element(value: Value, clause: &str) -> Result<Option<Element>> {
    match value {
        Value::Null => Ok(None),
        Value::Node(n) => Ok(Some(Element::Node(n))),
        Value::Relationship(e) => Ok(Some(Element::Edge(e))),
        other => Err(CypherError::TypeMismatch(format!(
            "{clause} expects a node or relationship, got {}",
            other.type_name()
        ))),
    }
}

impl<'q, A: Access> Executor<'q, A> {
    /// `CREATE`: creates every unbound node and every relationship of the
    /// pattern, binding them in `row`. With `merge`, a `null` property value
    /// is an error (see [`Executor::created_properties`]).
    pub(super) fn create_pattern(
        &mut self,
        pattern: &GraphPattern,
        row: &mut Row,
        merge: bool,
    ) -> Result<()> {
        let mut nodes = Vec::with_capacity(pattern.nodes.len());
        for node in &pattern.nodes {
            nodes.push(self.create_node(node, row, merge)?);
        }

        let mut rels = Vec::with_capacity(pattern.relationships.len());
        for rel in &pattern.relationships {
            rels.push(self.create_relationship(rel, &nodes, row, merge)?);
        }

        bind_created_paths(pattern, &nodes, &rels, row);
        Ok(())
    }

    /// The node for one node of a `CREATE` pattern: the bound node, or a new
    /// node that is then bound in `row`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::RuntimeError`] when the bound node does not
    /// exist or is deleted, [`CypherError::TypeMismatch`] when the variable
    /// is bound to a value that is not a node, and any error of
    /// [`Executor::created_properties`] or [`Access::create_node`].
    fn create_node(&mut self, node: &NodePattern, row: &mut Row, merge: bool) -> Result<NodeIndex> {
        let bound = node.binding.and_then(|b| row[b.0].as_deref().cloned());
        match bound {
            // A bound node may come from a parameter, so it must exist
            // and not be pending deletion.
            Some(Value::Node(id)) if self.graph().node(id).is_some() && self.node_alive(id) => {
                Ok(id)
            }
            Some(Value::Node(id)) => Err(CypherError::RuntimeError(format!(
                "cannot create a relationship to node {} that does not exist",
                id.index()
            ))),
            Some(other) => Err(CypherError::TypeMismatch(format!(
                "cannot create a relationship to a {}",
                other.type_name()
            ))),
            None => {
                let labels = self.created_labels(node, row)?;
                let properties = self.created_properties(node.properties, row, merge)?;
                let variable = node.binding.map(|b| self.binding_name(b));
                let id = self.access.create_node(variable, labels, properties)?;
                if let Some(b) = node.binding {
                    row[b.0] = Some(Rc::new(Value::Node(id)));
                }

                Ok(id)
            }
        }
    }

    /// Creates one relationship of a `CREATE` pattern between the pattern's
    /// `nodes` and binds it in `row`.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when the relationship does not
    /// have exactly one type, and any error of
    /// [`Executor::created_properties`] or [`Access::create_edge`].
    fn create_relationship(
        &mut self,
        rel: &RelationshipPattern,
        nodes: &[NodeIndex],
        row: &mut Row,
        merge: bool,
    ) -> Result<EdgeIndex> {
        let rel_type = self.created_type(rel, row)?;
        // `CREATE` requires a direction; an undirected `MERGE` creates
        // its relationship left to right.
        let (source, target) = match rel.direction {
            RelationshipDirection::RightToLeft => (nodes[rel.right], nodes[rel.left]),
            _ => (nodes[rel.left], nodes[rel.right]),
        };
        let properties = self.created_properties(rel.properties, row, merge)?;
        let variable = rel.binding.map(|b| self.binding_name(b));
        let id = self
            .access
            .create_edge(variable, source, target, rel_type, properties)?;
        if let Some(b) = rel.binding {
            row[b.0] = Some(Rc::new(Value::Relationship(id)));
        }

        Ok(id)
    }

    /// The labels of a new node: its static labels, then the labels of its
    /// label expression, in source order and without duplicates.
    ///
    /// # Errors
    ///
    /// Returns any error of [`check_creatable`] or [`Executor::label_names`].
    fn created_labels(&self, node: &NodePattern, row: &Row) -> Result<Vec<String>> {
        let mut parts = Vec::new();
        if let Some(expr) = &node.label_expression {
            creatable_labels(expr, &mut parts)?;
        }
        let parts: Vec<LabelExpr> = parts.into_iter().cloned().collect();
        let mut labels: Vec<String> = node
            .labels
            .iter()
            .map(|l| self.label(*l).to_owned())
            .collect();
        for name in self.label_names(&parts, row)? {
            if !labels.contains(&name) {
                labels.push(name);
            }
        }

        Ok(labels)
    }

    /// The type of a new relationship: its static type, or the single type
    /// its `$(expr)` evaluates to.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] unless there is exactly one
    /// type, and any error of [`Executor::label_names`].
    fn created_type(&self, rel: &RelationshipPattern, row: &Row) -> Result<String> {
        if let [rel_type] = rel.types.as_slice() {
            return Ok(self.q().rel_types[rel_type.0].clone());
        }

        let Some(expr @ LabelExpr::Dynamic(_)) = &rel.type_expression else {
            return Err(one_type_error());
        };
        let mut names = self.label_names(std::slice::from_ref(expr), row)?;
        match names.pop() {
            Some(name) if names.is_empty() => Ok(name),
            _ => Err(one_type_error()),
        }
    }

    /// The properties of a new element: its evaluated property map without
    /// `null` values. The map is evaluated after the earlier elements of the
    /// pattern are bound, so it can read them.
    ///
    /// `MERGE` (`merge`) rejects a `null` value: it never matches, so the
    /// clause would create a new element on every run.
    fn created_properties(
        &self,
        expr: Option<decypher::hir::ExprId>,
        row: &Row,
        merge: bool,
    ) -> Result<Properties> {
        let properties = self.properties(expr, row)?;
        if merge && let Some((key, _)) = properties.iter().find(|(_, v)| v.is_null()) {
            return Err(CypherError::RuntimeError(format!(
                "cannot MERGE with a null value for property `{key}`"
            )));
        }

        storable(properties)
    }

    /// The query outlives the executor's borrows, so names from it can be
    /// held while the graph is mutated.
    fn binding_name(&self, b: decypher::hir::BindingId) -> &'q str {
        let q: &'q Unit = self.q();
        &q.hir.arenas.bindings.get(b).name
    }

    /// The name of a property key of the current unit, borrowed from the
    /// query.
    fn key(&self, key: decypher::hir::arena::PropertyKeyId) -> &'q str {
        let q: &'q Unit = self.q();
        &q.keys[key.0]
    }

    /// The name of a label of the current unit, borrowed from the query.
    fn label(&self, label: decypher::hir::arena::LabelId) -> &'q str {
        let q: &'q Unit = self.q();
        &q.labels[label.0]
    }

    /// The property key of `n[key]` in `SET` / `REMOVE`.
    fn dynamic_key(&self, key: decypher::hir::ExprId, row: &Row) -> Result<String> {
        match self.eval(key, row)? {
            Value::String(k) => Ok(k),
            other => Err(CypherError::TypeMismatch(format!(
                "a dynamic property key must be a string, got {}",
                other.type_name()
            ))),
        }
    }

    /// The labels of `SET n:…` / `REMOVE n:…`, `CREATE` and `MERGE`: static
    /// names, and dynamic ones (`$(expr)`) that evaluate to a string or a
    /// list of strings.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::TypeMismatch`] for a dynamic label that is not
    /// a string or a list of strings, and [`CypherError::InvalidQuery`] for
    /// an empty name or another label expression.
    fn label_names(&self, labels: &[LabelExpr], row: &Row) -> Result<Vec<String>> {
        let not_a_string = |v: &Value| {
            CypherError::TypeMismatch(format!(
                "a dynamic label must be a string, got {}",
                v.type_name()
            ))
        };
        let mut names = Vec::new();
        for label in labels {
            match label {
                LabelExpr::Name(id) => names.push(self.label(*id).to_owned()),
                LabelExpr::Dynamic(e) => match self.eval(*e, row)? {
                    Value::String(s) => names.push(s),
                    Value::List(items) => {
                        for item in items {
                            match item {
                                Value::String(s) => names.push(s),
                                other => return Err(not_a_string(&other)),
                            }
                        }
                    }
                    other => return Err(not_a_string(&other)),
                },
                other => {
                    return Err(CypherError::InvalidQuery(format!(
                        "cannot set or remove the label expression {other:?}"
                    )));
                }
            }
        }

        if names.iter().any(String::is_empty) {
            return Err(CypherError::InvalidQuery(
                "a label or relationship type cannot be empty".into(),
            ));
        }

        Ok(names)
    }

    /// `MERGE`: the matches of the pattern, or the pattern created once.
    pub(super) fn merge(&mut self, m: &MergeOp, row: Row) -> Result<Vec<Row>> {
        let matches = self.match_pattern(&m.pattern, &row, &[], None)?;
        if matches.is_empty() {
            let mut row = row;
            self.create_pattern(&m.pattern, &mut row, true)?;
            self.set_items(&m.on_create, &row)?;
            return Ok(vec![row]);
        }
        for row in &matches {
            self.set_items(&m.on_match, row)?;
        }
        Ok(matches)
    }

    /// Sets one property after it checks that `value` can be stored.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::TypeMismatch`] when `value` cannot be a
    /// property value, and any error of [`Access::set_property`].
    fn set_value(&mut self, element: Element, key: &str, value: Value) -> Result<()> {
        if !value.is_property_value() {
            return Err(CypherError::TypeMismatch(format!(
                "property `{key}` cannot store a {}",
                value.type_name()
            )));
        }
        self.access.set_property(element, key, value)
    }

    /// The properties `SET n = x` / `SET n += x` copy: a map, or the
    /// properties of a node or relationship.
    fn property_map(&self, value: Value) -> Result<Option<Properties>> {
        match value {
            Value::Null => Ok(None),
            Value::Map(map) => Ok(Some(map)),
            Value::Node(_) | Value::Relationship(_) => Ok(self.element_properties(&value)),
            other => Err(CypherError::TypeMismatch(format!(
                "SET expects a map, got {}",
                other.type_name()
            ))),
        }
    }

    /// Applies the `SET` items to the elements in `row`, in order. A `null`
    /// target skips its item. `SET n = map` replaces all properties; `SET n
    /// += map` adds to them.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when a target is not a property.
    /// Returns [`CypherError::TypeMismatch`] for a target that is not a node
    /// or a relationship, a value that cannot be stored, or a bad key or
    /// label. Returns any error of the [`Access`].
    pub(super) fn set_items(&mut self, items: &[SetItem], row: &Row) -> Result<()> {
        for item in items {
            self.set_item(item, row)?;
        }

        Ok(())
    }

    /// Applies one `SET` item to the elements in `row`. See
    /// [`Executor::set_items`].
    fn set_item(&mut self, item: &SetItem, row: &Row) -> Result<()> {
        match item {
            SetItem::SetProperty { target, value } => {
                let ExprKind::Property { base, key } =
                    &self.q().hir.arenas.expressions.get(*target).kind
                else {
                    return Err(CypherError::InvalidQuery(
                        "SET needs a property as target".into(),
                    ));
                };
                let base = self.eval(*base, row)?;
                let value = self.eval(*value, row)?;
                if let Some(element) = element(base, "SET")? {
                    let key = self.key(*key);
                    self.set_value(element, key, value)?;
                }
            }
            SetItem::SetDynamicProperty { entity, key, value } => {
                let base = self.eval(*entity, row)?;
                let key = self.dynamic_key(*key, row)?;
                let value = self.eval(*value, row)?;
                if let Some(element) = element(base, "SET")? {
                    self.set_value(element, &key, value)?;
                }
            }
            SetItem::SetVariable { target, value }
            | SetItem::ReplaceProperties {
                entity: target,
                value,
            } => self.replace_properties(*target, *value, row)?,
            SetItem::MergeProperties { entity, value } => {
                self.merge_properties(*entity, *value, row)?;
            }
            SetItem::SetLabels { node, labels } => {
                self.change_labels(*node, labels, row, true)?;
            }
        }

        Ok(())
    }

    /// `SET n = map`: replaces all properties of the element bound to
    /// `target` with the map that `value` gives.
    ///
    /// A `null` element or map does nothing. The whole map is checked
    /// before the old properties are dropped.
    fn replace_properties(&mut self, target: BindingId, value: ExprId, row: &Row) -> Result<()> {
        let base = bound(row, target);
        let map = self.eval(value, row)?;
        let Some(element) = element(base, "SET")? else {
            return Ok(());
        };
        let Some(map) = self.property_map(map)? else {
            return Ok(());
        };
        // Validate the whole map before dropping the old properties.
        let map = storable(map)?;
        self.access.clear_properties(element)?;
        for (k, v) in map {
            self.set_value(element, &k, v)?;
        }

        Ok(())
    }

    /// `SET n += map`: adds the map that `value` gives to the properties of
    /// the element bound to `entity`.
    ///
    /// A `null` element or map does nothing.
    fn merge_properties(&mut self, entity: BindingId, value: ExprId, row: &Row) -> Result<()> {
        let base = bound(row, entity);
        let map = self.eval(value, row)?;
        let Some(element) = element(base, "SET")? else {
            return Ok(());
        };
        let Some(map) = self.property_map(map)? else {
            return Ok(());
        };
        for (k, v) in map {
            self.set_value(element, &k, v)?;
        }

        Ok(())
    }

    /// `SET n:…` (`add`) or `REMOVE n:…`: adds or removes labels on the node
    /// bound to `node`. A `null` node does nothing.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::TypeMismatch`] when `node` is bound to a value
    /// that is not a node, any error of [`Executor::label_names`], and any
    /// error of [`Access::set_label`].
    fn change_labels(
        &mut self,
        node: BindingId,
        labels: &[LabelExpr],
        row: &Row,
        add: bool,
    ) -> Result<()> {
        match bound(row, node) {
            Value::Null => Ok(()),
            Value::Node(n) => {
                for label in self.label_names(labels, row)? {
                    self.access.set_label(n, &label, add)?;
                }

                Ok(())
            }
            other => Err(CypherError::TypeMismatch(format!(
                "{} labels expects a node, got {}",
                if add { "SET" } else { "REMOVE" },
                other.type_name()
            ))),
        }
    }

    /// Applies the `REMOVE` items to the elements in `row`, in order. A
    /// `null` target skips its item.
    ///
    /// # Errors
    ///
    /// Returns [`CypherError::InvalidQuery`] when a target is not a property.
    /// Returns [`CypherError::TypeMismatch`] for a target that is not a node
    /// or a relationship, or a bad key or label. Returns any error of the
    /// [`Access`].
    pub(super) fn remove_items(&mut self, items: &[RemoveItem], row: &Row) -> Result<()> {
        for item in items {
            match item {
                RemoveItem::Property { target } => {
                    let ExprKind::Property { base, key } =
                        &self.q().hir.arenas.expressions.get(*target).kind
                    else {
                        return Err(CypherError::InvalidQuery(
                            "REMOVE needs a property as target".into(),
                        ));
                    };
                    let base = self.eval(*base, row)?;
                    if let Some(element) = element(base, "REMOVE")? {
                        let key = self.key(*key);
                        self.access.set_property(element, key, Value::Null)?;
                    }
                }
                RemoveItem::DynamicProperty { entity, key } => {
                    let base = self.eval(*entity, row)?;
                    let key = self.dynamic_key(*key, row)?;
                    if let Some(element) = element(base, "REMOVE")? {
                        self.access.set_property(element, &key, Value::Null)?;
                    }
                }
                RemoveItem::Labels { node, labels } => {
                    self.change_labels(*node, labels, row, false)?;
                }
            }
        }
        Ok(())
    }
}

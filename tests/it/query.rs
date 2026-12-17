//! Integration tests for the query execution engine, with the helpers and
//! custom node and edge types that its submodules share.

mod failure;
mod filtering;
mod matching;
mod mutation;
mod prepared;
mod projection;

use petgraph_decypher::{
    CypherEdge, CypherEdgeMut, CypherNode, CypherNodeMut, Parameters, Properties, QueryResult,
    Value,
};
use std::collections::HashMap;

/// The values of column `name`, one per row.
fn column(result: &QueryResult, name: &str) -> Vec<Value> {
    assert!(
        result.columns().iter().any(|c| c == name),
        "no column {name:?} in {:?}",
        result.columns()
    );
    result.column(name).cloned().collect()
}

/// The string values of column `name`, one per row.
fn strings(result: &QueryResult, name: &str) -> Vec<String> {
    column(result, name)
        .into_iter()
        .map(|v| match v {
            Value::String(s) => s,
            other => panic!("expected a string in column {name:?}, got {other:?}"),
        })
        .collect()
}

fn params<const N: usize>(entries: [(&str, Value); N]) -> Parameters {
    entries
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v))
        .collect()
}

#[derive(Debug, Clone, PartialEq)]
struct CustomNode {
    labels: Vec<String>,
    properties: HashMap<String, Value>,
}

impl CypherNode for CustomNode {
    fn labels(&self) -> impl Iterator<Item = &str> {
        self.labels.iter().map(String::as_str)
    }

    fn property(&self, key: &str) -> Option<&Value> {
        self.properties.get(key)
    }

    fn properties(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.properties.iter().map(|(k, v)| (k.as_str(), v))
    }
}

impl CypherNodeMut for CustomNode {
    fn from_cypher(_variable: Option<&str>, labels: Vec<String>, properties: Properties) -> Self {
        Self {
            labels,
            properties: properties.into_iter().collect(),
        }
    }

    fn add_label(&mut self, label: &str) {
        if !self.has_label(label) {
            self.labels.push(label.to_owned());
        }
    }

    fn remove_label(&mut self, label: &str) {
        self.labels.retain(|l| l != label);
    }

    fn set_property(&mut self, key: &str, value: Value) {
        if value.is_null() {
            self.properties.remove(key);
        } else {
            self.properties.insert(key.to_owned(), value);
        }
    }

    fn clear_properties(&mut self) {
        self.properties.clear();
    }
}

#[derive(Debug, Clone, PartialEq)]
struct CustomEdge {
    rel_type: String,
    properties: HashMap<String, Value>,
}

impl CypherEdge for CustomEdge {
    fn rel_type(&self) -> &str {
        &self.rel_type
    }

    fn property(&self, key: &str) -> Option<&Value> {
        self.properties.get(key)
    }

    fn properties(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.properties.iter().map(|(k, v)| (k.as_str(), v))
    }
}

impl CypherEdgeMut for CustomEdge {
    fn from_cypher(_variable: Option<&str>, rel_type: String, properties: Properties) -> Self {
        Self {
            rel_type,
            properties: properties.into_iter().collect(),
        }
    }

    fn set_property(&mut self, key: &str, value: Value) {
        if value.is_null() {
            self.properties.remove(key);
        } else {
            self.properties.insert(key.to_owned(), value);
        }
    }

    fn clear_properties(&mut self) {
        self.properties.clear();
    }
}

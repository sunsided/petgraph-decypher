//! Query results.

use crate::value::Value;

/// The rows a query returns, with its column names.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueryResult {
    /// Column names in `RETURN` order.
    columns: Vec<String>,
    /// The rows in order. Each row holds one value per entry of `columns`.
    rows: Vec<Vec<Value>>,
}

/// One row of a [`QueryResult`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Row<'a> {
    /// The column names of the [`QueryResult`] this row belongs to.
    columns: &'a [String],
    /// The values of this row, in the order of `columns`.
    values: &'a [Value],
}

impl QueryResult {
    /// Wraps `rows`. Each row must hold one value per entry of `columns`.
    pub(crate) fn new(columns: Vec<String>, rows: Vec<Vec<Value>>) -> Self {
        Self { columns, rows }
    }

    /// Column names in `RETURN` order.
    #[must_use]
    pub fn columns(&self) -> &[String] {
        &self.columns
    }

    /// The number of rows.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Whether there are no rows.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The rows in order.
    pub fn rows(&self) -> impl ExactSizeIterator<Item = Row<'_>> {
        self.rows.iter().map(|values| Row {
            columns: &self.columns,
            values,
        })
    }

    /// The values of column `name`, one per row; empty if there is no such
    /// column.
    pub fn column(&self, name: &str) -> impl Iterator<Item = &Value> {
        let index = self.columns.iter().position(|c| c == name);
        self.rows.iter().filter_map(move |row| row.get(index?))
    }

    /// The raw rows, each with one value per column.
    #[must_use]
    pub fn into_rows(self) -> Vec<Vec<Value>> {
        self.rows
    }
}

impl<'a> Row<'a> {
    /// The value of column `name`.
    #[must_use]
    pub fn get(&self, name: &str) -> Option<&'a Value> {
        let index = self.columns.iter().position(|c| c == name)?;
        self.values.get(index)
    }

    /// The values in column order.
    #[must_use]
    pub fn values(&self) -> &'a [Value] {
        self.values
    }

    /// `(column, value)` pairs in column order.
    pub fn iter(&self) -> impl Iterator<Item = (&'a str, &'a Value)> {
        self.columns.iter().map(String::as_str).zip(self.values)
    }
}

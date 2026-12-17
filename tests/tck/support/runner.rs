//! Expands TCK feature files into scenarios and interprets their steps.

use std::collections::BTreeMap;
use std::path::Path;

use petgraph_decypher::CypherError;

use super::engine::{Engine, ExecError, Snapshot, Table};
use super::gherkin::{self, Step};
use super::value::{self, TckValue};

/// One executable scenario; outlines yield one per example row.
pub struct Scenario {
    /// `<feature path relative to features/>:<line>`, plus `#<n>` for the
    /// n-th example row of an outline.
    pub id: String,
    /// The scenario name, with the outline placeholders of the example row filled in.
    pub name: String,
    /// The background steps, then the scenario steps, with placeholders filled in.
    steps: Vec<Step>,
    /// `true` if the feature, the scenario or the `Examples` block has the `@ignore` tag.
    ignored: bool,
}

/// The result of one scenario run.
pub enum Outcome {
    /// All steps succeeded.
    Pass,
    /// A step failed. The message tells why.
    Fail(String),
    /// The harness cannot run the scenario. The message tells why.
    Skip(String),
}

/// Parses a feature file and expands its scenarios. With `ids_by_name`, a
/// scenario's id names it by its name instead of its line, so that the id
/// survives edits elsewhere in a generated file.
pub fn load(features_dir: &Path, path: &Path, ids_by_name: bool) -> Vec<Scenario> {
    let source = std::fs::read_to_string(path)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    let feature =
        gherkin::parse(&source).unwrap_or_else(|e| panic!("cannot parse {}: {e}", path.display()));
    let rel = path
        .strip_prefix(features_dir)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/");
    let feature_ignored = is_ignored(&feature.tags);

    let mut out = Vec::new();
    for scenario in &feature.scenarios {
        let id = if ids_by_name {
            format!("{rel}:{}", scenario.name)
        } else {
            format!("{rel}:{}", scenario.line)
        };
        let ignored = feature_ignored || is_ignored(&scenario.tags);
        let base: Vec<Step> = feature
            .background
            .iter()
            .chain(&scenario.steps)
            .cloned()
            .collect();
        if scenario.examples.is_empty() {
            out.push(Scenario {
                id,
                name: scenario.name.clone(),
                steps: base,
                ignored,
            });
        } else {
            expand_outline(&id, scenario, &base, ignored, &mut out);
        }
    }

    out
}

/// Adds one scenario per example row of the outline `scenario` to `out`.
///
/// `id` is the id of the outline; each row adds `#<n>`, counted from 1 across
/// all `Examples` blocks. `base` holds the background and outline steps with
/// their placeholders. `ignored` is `true` if the feature or the outline has
/// the `@ignore` tag.
fn expand_outline(
    id: &str,
    scenario: &gherkin::Scenario,
    base: &[Step],
    ignored: bool,
    out: &mut Vec<Scenario>,
) {
    let mut n = 0;
    for examples in &scenario.examples {
        let Some((header, rows)) = examples.rows.split_first() else {
            continue;
        };

        for row in rows {
            n += 1;
            let subst = |s: &str| {
                header.iter().zip(row).fold(s.to_owned(), |acc, (k, v)| {
                    acc.replace(&format!("<{k}>"), v)
                })
            };
            out.push(Scenario {
                id: format!("{id}#{n}"),
                name: subst(&scenario.name),
                steps: base.iter().map(|step| fill_step(step, &subst)).collect(),
                ignored: ignored || is_ignored(&examples.tags),
            });
        }
    }
}

/// A copy of `step` with `subst` applied to its text, doc string and table cells.
fn fill_step(step: &Step, subst: &impl Fn(&str) -> String) -> Step {
    Step {
        text: subst(&step.text),
        docstring: step.docstring.as_deref().map(subst),
        table: step
            .table
            .iter()
            .map(|r| r.iter().map(|c| subst(c)).collect())
            .collect(),
    }
}

/// Returns `true` if `tags` contains the `ignore` tag.
fn is_ignored(tags: &[String]) -> bool {
    tags.iter().any(|t| t == "ignore")
}

/// Runs one scenario.
pub fn run(scenario: &Scenario, graphs_dir: &Path) -> Outcome {
    if scenario.ignored {
        return Outcome::Skip("tagged @ignore".into());
    }
    let mut state = State {
        engine: Engine::default(),
        params: BTreeMap::new(),
        result: None,
        before: None,
    };
    for step in &scenario.steps {
        match state.step(step, graphs_dir) {
            Ok(()) => {}
            Err(StepError::Fail(m)) => return Outcome::Fail(m),
            Err(StepError::Skip(m)) => return Outcome::Skip(m),
        }
    }
    Outcome::Pass
}

/// Why a step stopped the scenario.
enum StepError {
    /// The step failed. Becomes [`Outcome::Fail`].
    Fail(String),
    /// The harness cannot run the step. Becomes [`Outcome::Skip`].
    Skip(String),
}

/// Returns a [`StepError::Fail`] with `message`.
///
/// # Errors
///
/// Always returns an error.
fn fail<T>(message: impl Into<String>) -> Result<T, StepError> {
    Err(StepError::Fail(message.into()))
}

/// The state of one scenario run, from one step to the next.
struct State {
    /// The engine with the scenario graph.
    engine: Engine,
    /// The parameters from `parameters are:` steps, by name.
    params: BTreeMap<String, TckValue>,
    /// The result of the last query step. `None` until a query step runs.
    result: Option<Result<Table, ExecError>>,
    /// The graph before the last query step. A side-effect step consumes it.
    before: Option<Snapshot>,
}

impl State {
    /// Runs one step and updates the state.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if the step fails or has an unknown form.
    /// Returns [`StepError::Skip`] for steps that need a test procedure.
    fn step(&mut self, step: &Step, graphs_dir: &Path) -> Result<(), StepError> {
        let text = step.text.as_str();
        let docstring = || step.docstring.as_deref().unwrap_or("");
        let table = || step.table.as_slice();

        if text == "an empty graph" || text == "any graph" {
            return Ok(());
        }
        if let Some(name) = text
            .strip_prefix("the ")
            .and_then(|t| t.strip_suffix(" graph"))
        {
            return self.named_graph(name, graphs_dir);
        }
        if text == "having executed:" {
            return self.setup(docstring());
        }
        if text == "parameters are:" {
            return self.parameters(table());
        }
        if text.starts_with("there exists a procedure") {
            return Err(StepError::Skip("needs a test procedure".into()));
        }
        if text == "executing query:" || text == "executing control query:" {
            return self.execute(docstring());
        }
        if text == "the result should be empty" {
            return self.expect_empty();
        }
        if let Some(mode) = text.strip_prefix("the result should be") {
            let ordered = mode.contains("in order");
            let sort_lists = mode.contains("ignoring element order for lists");
            return self.compare(table(), ordered, sort_lists);
        }
        if text.starts_with("no side effects") {
            return self.side_effects(&[]);
        }
        if text == "the side effects should be:" {
            return self.side_effects(table());
        }
        if let Some(rest) = text.strip_prefix("a ").or_else(|| text.strip_prefix("an "))
            && let Some((kind, _)) = rest.split_once(" should be raised")
        {
            return self.expect_error(kind, rest);
        }
        fail(format!("unknown step `{text}`"))
    }

    /// Loads the named graph `name` from its script below `graphs_dir`.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if the script cannot be read or its setup fails.
    fn named_graph(&mut self, name: &str, graphs_dir: &Path) -> Result<(), StepError> {
        let script = graphs_dir.join(name).join(format!("{name}.cypher"));
        let query = std::fs::read_to_string(&script)
            .map_err(|e| StepError::Fail(format!("named graph {name}: {e}")))?;

        self.setup(&query)
    }

    /// Stores the parameters of a `parameters are:` table: one name and value per row.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if a row has not two cells or a value does not parse.
    fn parameters(&mut self, table: &[Vec<String>]) -> Result<(), StepError> {
        for row in table {
            let [name, cell] = row.as_slice() else {
                return fail(format!("malformed parameter row {row:?}"));
            };
            let value = value::parse(cell).map_err(StepError::Fail)?;
            self.params.insert(name.clone(), value);
        }

        Ok(())
    }

    /// Runs `query` and keeps its result and the graph before it.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if `query` is blank. A failing query is not
    /// an error here: a later step checks the result.
    fn execute(&mut self, query: &str) -> Result<(), StepError> {
        if query.trim().is_empty() {
            return fail("harness: query step without a query");
        }

        self.before = Some(self.engine.snapshot());
        self.result = Some(self.engine.execute(query, &self.params));

        Ok(())
    }

    /// Checks that the last query returned no rows.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if no query ran, the query failed, or it returned rows.
    fn expect_empty(&self) -> Result<(), StepError> {
        let table = self.table()?;
        if !table.rows.is_empty() {
            return fail(format!("expected no rows, got {}", table.rows.len()));
        }

        Ok(())
    }

    /// Runs a setup query on the engine.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if the setup query fails.
    fn setup(&mut self, query: &str) -> Result<(), StepError> {
        self.engine
            .setup(query)
            .map_err(|e| StepError::Fail(format!("setup failed: {e}")))
    }

    /// Returns the table of the last query.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if no query ran or the last query failed.
    fn table(&self) -> Result<&Table, StepError> {
        match &self.result {
            Some(Ok(table)) => Ok(table),
            Some(Err(e)) => fail(e.to_string()),
            None => fail("no query was executed"),
        }
    }

    /// Compares the result of the last query with an expected table.
    ///
    /// The first row of `expected` is the header. The column order does not matter.
    /// Without `ordered`, the row order does not matter. With `sort_lists`, the element order in lists does not matter.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if no query ran, the query failed, or the columns or rows differ.
    fn compare(
        &self,
        expected: &[Vec<String>],
        ordered: bool,
        sort_lists: bool,
    ) -> Result<(), StepError> {
        let table = self.table()?;
        let Some((header, rows)) = expected.split_first() else {
            return fail("expected result table without header");
        };

        let mut actual_columns = table.columns.clone();
        let mut expected_columns = header.clone();
        actual_columns.sort();
        expected_columns.sort();
        if actual_columns != expected_columns {
            return fail(format!(
                "columns differ: expected {header:?}, got {:?}",
                table.columns
            ));
        }

        let mut want = rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| value::parse(cell).map(|v| v.canonical(sort_lists)))
                    .collect::<Result<Vec<_>, _>>()
            })
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| StepError::Fail(format!("harness: {e}")))?;
        let mut got: Vec<Vec<String>> = table
            .rows
            .iter()
            .map(|row| {
                header
                    .iter()
                    .map(|col| {
                        row.get(col)
                            .map_or_else(|| "<missing>".into(), |v| v.canonical(sort_lists))
                    })
                    .collect()
            })
            .collect();
        if !ordered {
            want.sort();
            got.sort();
        }
        if want != got {
            return fail(format!(
                "rows differ: expected {}, got {}",
                render_rows(&want),
                render_rows(&got)
            ));
        }
        Ok(())
    }

    /// Compares the graph change of the last query with expected side-effect counts.
    ///
    /// Each row of `expected` is a key such as `+nodes` and a count. A missing key expects 0.
    ///
    /// # Errors
    ///
    /// Returns [`StepError::Fail`] if the query failed, a row is malformed, or a count differs.
    fn side_effects(&mut self, expected: &[Vec<String>]) -> Result<(), StepError> {
        self.table()?;
        let Some(before) = self.before.take() else {
            return fail("no query was executed");
        };
        let actual = graph_changes(&before, &self.engine.snapshot());
        let want = expected_side_effects(expected)?;
        let diffs: Vec<String> = actual
            .iter()
            .filter_map(|(key, got)| {
                let want = want.get(key).copied().unwrap_or(0);
                (want != *got).then(|| format!("{key}: expected {want}, got {got}"))
            })
            .collect();
        if diffs.is_empty() {
            Ok(())
        } else {
            fail(format!("side effects differ: {}", diffs.join(", ")))
        }
    }

    /// `a <Kind> should be raised at <phase>: <Detail>`: the query must fail in
    /// that phase (preparing it is compile time, executing it runtime), and a
    /// runtime `TypeError` must be a type mismatch. The detail is not checked:
    /// the crate's errors carry no TCK error codes.
    fn expect_error(&self, kind: &str, description: &str) -> Result<(), StepError> {
        let phase = description
            .split(" should be raised at ")
            .nth(1)
            .and_then(|rest| rest.split(':').next())
            .unwrap_or("any time")
            .trim();
        match &self.result {
            Some(Err(e @ ExecError::Failed { compile, error })) => {
                let phase_ok = match phase {
                    "compile time" => *compile,
                    "runtime" => !*compile,
                    _ => true,
                };
                let kind_ok = kind != "TypeError"
                    || *compile
                    || matches!(error, CypherError::TypeMismatch(_));
                if phase_ok && kind_ok {
                    Ok(())
                } else {
                    fail(format!("expected {description}, got {e}"))
                }
            }
            Some(Err(e @ ExecError::Unsupported(_))) => fail(format!("expected {kind}, got {e}")),
            Some(Ok(table)) => fail(format!(
                "expected {description}, got {} row(s)",
                table.rows.len()
            )),
            None => fail("no query was executed"),
        }
    }
}

/// The side-effect counts between the graphs `before` and `after`, by TCK key
/// such as `+nodes`.
fn graph_changes(before: &Snapshot, after: &Snapshot) -> [(&'static str, i64); 8] {
    let count = |a: usize| i64::try_from(a).expect("a count fits in i64");
    [
        (
            "+nodes",
            count(after.nodes.difference(&before.nodes).count()),
        ),
        (
            "-nodes",
            count(before.nodes.difference(&after.nodes).count()),
        ),
        (
            "+relationships",
            count(after.rels.difference(&before.rels).count()),
        ),
        (
            "-relationships",
            count(before.rels.difference(&after.rels).count()),
        ),
        (
            "+labels",
            count(after.labels.difference(&before.labels).count()),
        ),
        (
            "-labels",
            count(before.labels.difference(&after.labels).count()),
        ),
        (
            "+properties",
            count(after.properties.difference(&before.properties).count()),
        ),
        (
            "-properties",
            count(before.properties.difference(&after.properties).count()),
        ),
    ]
}

/// Parses the rows of a side-effects table into counts by key.
///
/// # Errors
///
/// Returns [`StepError::Fail`] if a row has not two cells or a count does not parse.
fn expected_side_effects(expected: &[Vec<String>]) -> Result<BTreeMap<&str, i64>, StepError> {
    let mut want = BTreeMap::new();
    for row in expected {
        let [key, n] = row.as_slice() else {
            return fail(format!("malformed side effect row {row:?}"));
        };
        let n = n
            .trim()
            .parse()
            .map_err(|_| StepError::Fail(format!("bad side effect count {n:?}")))?;
        want.insert(key.trim(), n);
    }

    Ok(want)
}

/// Renders rows as `{[a | b], [c | d]}` for failure messages.
fn render_rows(rows: &[Vec<String>]) -> String {
    let rendered: Vec<String> = rows
        .iter()
        .map(|r| format!("[{}]", r.join(" | ")))
        .collect();
    format!("{{{}}}", rendered.join(", "))
}

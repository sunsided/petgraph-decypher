//! A minimal parser for the Gherkin subset the openCypher TCK uses: tags,
//! `Feature`, `Background`, `Scenario`, `Scenario Outline` with `Examples`,
//! steps with doc strings or tables, and comments.

/// One parsed `.feature` file.
#[derive(Debug, Default)]
pub struct Feature {
    /// The tags on the `Feature:` line, without the leading `@`.
    pub tags: Vec<String>,
    /// The `Background` steps. Every scenario of the feature runs them first.
    pub background: Vec<Step>,
    /// The scenarios and scenario outlines in file order.
    pub scenarios: Vec<Scenario>,
}

/// One `Scenario` or `Scenario Outline`.
#[derive(Debug, Default)]
pub struct Scenario {
    /// The text after the keyword, trimmed.
    pub name: String,
    /// 1-based line of the `Scenario:` keyword.
    pub line: usize,
    /// The tags of the scenario, without the leading `@`. Feature tags are not included.
    pub tags: Vec<String>,
    /// The steps in file order, without the background steps.
    pub steps: Vec<Step>,
    /// The `Examples` blocks of an outline. Empty for a plain scenario.
    pub examples: Vec<Examples>,
}

/// One `Examples` block of a scenario outline.
#[derive(Debug, Default)]
pub struct Examples {
    /// The tags of this block, without the leading `@`.
    pub tags: Vec<String>,
    /// The table rows as cells. The first row is the header with the placeholder names.
    pub rows: Vec<Vec<String>>,
}

/// One `Given`, `When`, `Then`, `And` or `But` step.
#[derive(Debug, Clone, Default)]
pub struct Step {
    /// The text after the keyword, trimmed.
    pub text: String,
    /// The doc string below the step, with the common indent of the opening `"""` removed.
    pub docstring: Option<String>,
    /// The data table below the step, as rows of unescaped cells. Empty if the step has no table.
    pub table: Vec<Vec<String>>,
}

/// The keywords that start a step. The trailing space prevents matches on longer words.
const STEP_KEYWORDS: [&str; 5] = ["Given ", "When ", "Then ", "And ", "But "];

/// The block that receives the next step, doc string or table.
enum Target {
    /// No block yet: the parser has not seen `Background`, `Scenario` or `Examples`.
    None,
    /// The `Background` block.
    Background,
    /// The last scenario.
    Scenario,
    /// The last `Examples` block. Only tables can follow.
    Examples,
}

/// Parses the text of a `.feature` file.
///
/// # Errors
///
/// Returns an error message with the line number if a step, doc string or table has no
/// block to go in, a doc string has no end, or a line has an unknown form.
pub fn parse(source: &str) -> Result<Feature, String> {
    let mut parser = Parser {
        feature: Feature::default(),
        tags: Vec::new(),
        target: Target::None,
    };
    let mut lines = source.lines().enumerate();

    while let Some((index, raw)) = lines.next() {
        let line = raw.trim();
        let line_no = index + 1;
        if line.is_empty() || line.starts_with('#') || parser.header(line, line_no)? {
            continue;
        }

        if let Some(keyword) = STEP_KEYWORDS.iter().find(|k| line.starts_with(*k)) {
            parser.step(line[keyword.len()..].trim(), line_no)?;
        } else if line.starts_with("\"\"\"") {
            let body = doc_string(&mut lines, raw, line_no)?;
            parser.doc_string(body, line_no)?;
        } else if line.starts_with('|') {
            parser.table_row(table_row(line), line_no)?;
        } else {
            return Err(format!("line {line_no}: cannot parse `{line}`"));
        }
    }

    Ok(parser.feature)
}

/// The state of [`parse`] between lines.
struct Parser {
    /// The feature parsed so far.
    feature: Feature,
    /// The tags seen since the last `Feature`, `Scenario` or `Examples` line.
    /// The next of these lines takes them.
    tags: Vec<String>,
    /// The block that receives the next step, doc string or table.
    target: Target,
}

impl Parser {
    /// Handles `line` if it is a tag line or starts a feature or block.
    ///
    /// Returns `true` if it handled the line, `false` if the line is a step,
    /// doc string, table or unknown.
    ///
    /// # Errors
    ///
    /// Returns an error message if `Examples` comes before any scenario.
    fn header(&mut self, line: &str, line_no: usize) -> Result<bool, String> {
        if line.starts_with('@') {
            self.tags.extend(
                line.split_whitespace()
                    .map(|t| t.trim_start_matches('@').to_owned()),
            );
        } else if line.starts_with("Feature:") {
            self.feature.tags = std::mem::take(&mut self.tags);
        } else if line.starts_with("Background:") {
            self.target = Target::Background;
        } else if let Some(name) = line
            .strip_prefix("Scenario Outline:")
            .or_else(|| line.strip_prefix("Scenario:"))
        {
            self.start_scenario(name, line_no);
        } else if line.starts_with("Examples:") {
            self.start_examples(line_no)?;
        } else {
            return Ok(false);
        }

        Ok(true)
    }

    /// Starts a scenario called `name` (untrimmed) on line `line_no`.
    fn start_scenario(&mut self, name: &str, line_no: usize) {
        self.feature.scenarios.push(Scenario {
            name: name.trim().to_owned(),
            line: line_no,
            tags: std::mem::take(&mut self.tags),
            ..Scenario::default()
        });
        self.target = Target::Scenario;
    }

    /// Starts an `Examples` block in the last scenario.
    ///
    /// # Errors
    ///
    /// Returns an error message if there is no scenario yet.
    fn start_examples(&mut self, line_no: usize) -> Result<(), String> {
        let scenario = self
            .feature
            .scenarios
            .last_mut()
            .ok_or(format!("line {line_no}: Examples outside a scenario"))?;
        scenario.examples.push(Examples {
            tags: std::mem::take(&mut self.tags),
            rows: Vec::new(),
        });
        self.target = Target::Examples;

        Ok(())
    }

    /// The step list of the current block, or `None` if the block takes no steps.
    fn steps(&mut self) -> Option<&mut Vec<Step>> {
        match self.target {
            Target::Background => Some(&mut self.feature.background),
            Target::Scenario => self.feature.scenarios.last_mut().map(|s| &mut s.steps),
            Target::Examples | Target::None => None,
        }
    }

    /// The last step of the current block, or `None` if there is none.
    fn last_step(&mut self) -> Option<&mut Step> {
        self.steps().and_then(|s| s.last_mut())
    }

    /// Adds a step with the trimmed `text` to the current block.
    ///
    /// # Errors
    ///
    /// Returns an error message if the current block takes no steps.
    fn step(&mut self, text: &str, line_no: usize) -> Result<(), String> {
        let steps = self
            .steps()
            .ok_or(format!("line {line_no}: step outside a scenario"))?;
        steps.push(Step {
            text: text.to_owned(),
            ..Step::default()
        });

        Ok(())
    }

    /// Attaches the doc string `body` to the last step.
    ///
    /// # Errors
    ///
    /// Returns an error message if there is no step to attach it to.
    fn doc_string(&mut self, body: String, line_no: usize) -> Result<(), String> {
        let step = self
            .last_step()
            .ok_or(format!("line {line_no}: doc string without a step"))?;
        step.docstring = Some(body);

        Ok(())
    }

    /// Adds a table `row` to the last `Examples` block or to the last step.
    ///
    /// # Errors
    ///
    /// Returns an error message if there is no block or step to take the row.
    fn table_row(&mut self, row: Vec<String>, line_no: usize) -> Result<(), String> {
        if let Target::Examples = self.target {
            let examples = self
                .feature
                .scenarios
                .last_mut()
                .and_then(|s| s.examples.last_mut())
                .ok_or(format!("line {line_no}: table outside Examples"))?;
            examples.rows.push(row);
        } else {
            let step = self
                .last_step()
                .ok_or(format!("line {line_no}: table without a step"))?;
            step.table.push(row);
        }

        Ok(())
    }
}

/// Reads the body of a doc string from `lines` up to the closing `"""`.
///
/// `open` is the raw line with the opening `"""`. Each body line loses at most
/// as much leading whitespace as `open` has.
///
/// # Errors
///
/// Returns an error message if `lines` ends before the closing `"""`.
fn doc_string<'a>(
    lines: &mut impl Iterator<Item = (usize, &'a str)>,
    open: &str,
    line_no: usize,
) -> Result<String, String> {
    let indent = open.len() - open.trim_start().len();
    let mut body = Vec::new();
    loop {
        let (_, doc_line) = lines
            .next()
            .ok_or(format!("line {line_no}: unterminated doc string"))?;
        if doc_line.trim() == "\"\"\"" {
            break;
        }

        let strip = doc_line
            .char_indices()
            .take_while(|(i, c)| *i < indent && c.is_whitespace())
            .count();
        body.push(&doc_line[strip..]);
    }

    Ok(body.join("\n"))
}

/// Splits `| a | b\|c |` into cells, applying Gherkin's cell escapes
/// (`\|`, `\\`, `\n`).
fn table_row(line: &str) -> Vec<String> {
    let inner = line.trim().trim_start_matches('|');
    let mut cells = Vec::new();
    let mut cell = String::new();
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() {
                Some('|') => cell.push('|'),
                Some('\\') | None => cell.push('\\'),
                Some('n') => cell.push('\n'),
                Some(other) => {
                    cell.push('\\');
                    cell.push(other);
                }
            },
            '|' => cells.push(std::mem::take(&mut cell).trim().to_owned()),
            c => cell.push(c),
        }
    }
    cells
}

//! The driver shared by the TCK gate (`tests/tck.rs`) and the function
//! conformance gate (`tests/conformance.rs`): loads the feature files of one
//! suite, runs every scenario, prints a tally, and checks the failures
//! against the suite's `known_failures.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use super::runner::{self, Outcome};
use super::value;

/// One suite: its directory (holding `features/`, `graphs/` and
/// `known_failures.txt`), its title, and the prefix of its environment
/// variables (`<PREFIX>_FILTER`, `<PREFIX>_VERBOSE`, `<PREFIX>_BLESS`).
pub struct Suite<'a> {
    /// The suite directory. It holds `features/`, `graphs/` and `known_failures.txt`.
    pub dir: PathBuf,
    /// The suite name in the printed tally.
    pub title: &'a str,
    /// The prefix of the environment variables that control the run, such as `TCK`.
    pub env_prefix: &'a str,
    /// The command that regenerates `known_failures.txt`, for messages.
    pub test_name: &'a str,
    /// Significant digits floats are compared with; 0 compares exactly.
    pub float_digits: usize,
    /// Identify scenarios by name rather than line (see [`runner::load`]).
    pub ids_by_name: bool,
}

/// Adds all `.feature` files below `dir` to `out`, in sorted path order.
///
/// # Panics
///
/// Panics if a directory or a directory entry cannot be read.
fn feature_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", dir.display()))
        .map(|e| e.expect("directory entry").path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            feature_files(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "feature") {
            out.push(path);
        }
    }
}

/// Runs `f`, turning a panic into a failure message.
fn guarded(f: impl FnOnce() -> Outcome) -> Outcome {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|payload| {
        let message = payload
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<non-string payload>".to_owned());
        Outcome::Fail(format!("panic: {message}"))
    })
}

/// Joins the whitespace-separated words of `s` with single spaces.
///
/// Cuts the result after `max` characters and adds `…`.
fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &flat[..i]),
        None => flat,
    }
}

/// Scenario ids listed in `known_failures.txt`.
fn load_known_failures(path: &Path) -> BTreeSet<String> {
    std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .map(|line| line.split(" # ").next().unwrap_or("").trim())
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// `clauses/match/Match1.feature:12` → `clauses/match`.
fn category(id: &str) -> String {
    let path = id.split(':').next().unwrap_or(id);
    let mut parts: Vec<&str> = path.split('/').collect();
    parts.pop();
    if parts.is_empty() {
        "(root)".into()
    } else {
        parts.join("/")
    }
}

/// The scenario counts of one category, or of the whole suite.
#[derive(Default)]
struct Tally {
    /// The number of scenarios that passed.
    pass: usize,
    /// The number of scenarios that failed, panic included.
    fail: usize,
    /// The number of skipped scenarios.
    skip: usize,
}

/// The settings of one run, read from the `<PREFIX>_*` environment variables.
struct Options {
    /// `<PREFIX>_FILTER`: run only scenarios whose id or name contains it.
    /// `None` if unset or empty.
    filter: Option<String>,
    /// `<PREFIX>_VERBOSE`: print every failure, not only the new ones.
    verbose: bool,
    /// `<PREFIX>_BLESS` set to `1` or `true`: rewrite `known_failures.txt`.
    bless: bool,
}

impl Options {
    /// Reads the options for the environment variables that start with `prefix`.
    fn from_env(prefix: &str) -> Self {
        Self {
            filter: std::env::var(format!("{prefix}_FILTER"))
                .ok()
                .filter(|f| !f.is_empty()),
            verbose: std::env::var_os(format!("{prefix}_VERBOSE")).is_some(),
            bless: std::env::var(format!("{prefix}_BLESS"))
                .is_ok_and(|v| matches!(v.as_str(), "1" | "true")),
        }
    }
}

/// The outcomes of all scenarios of one run.
#[derive(Default)]
struct Results {
    /// The scenario counts by category.
    tallies: BTreeMap<String, Tally>,
    /// The failure message by scenario id.
    failures: BTreeMap<String, String>,
    /// The number of skipped scenarios by skip reason.
    skips: BTreeMap<String, usize>,
}

/// Runs every scenario of `suite` and enforces its known-failures gate.
pub fn run_suite(suite: &Suite) -> ExitCode {
    value::self_check();
    value::set_float_digits(suite.float_digits);

    let prefix = suite.env_prefix;
    let options = Options::from_env(prefix);
    if options.bless && options.filter.is_some() {
        eprintln!(
            "{prefix}_BLESS with {prefix}_FILTER would drop the known failures outside the filter"
        );
        return ExitCode::FAILURE;
    }

    let scenarios = load_scenarios(suite, options.filter.as_deref());
    let results = run_scenarios(&scenarios, &suite.dir.join("graphs"));
    print_report(suite.title, &results, options.verbose);

    let known_path = suite.dir.join("known_failures.txt");
    if options.bless {
        bless(suite, &results.failures, &known_path);
        return ExitCode::SUCCESS;
    }

    if options.filter.is_some() {
        println!("{prefix}_FILTER is set; the known-failures gate is not enforced.");
        return ExitCode::SUCCESS;
    }

    check_gate(suite, &results.failures, &known_path)
}

/// Loads the scenarios of all feature files of `suite`. With `filter`, keeps
/// only the scenarios whose id or name contains it.
fn load_scenarios(suite: &Suite, filter: Option<&str>) -> Vec<runner::Scenario> {
    let features_dir = suite.dir.join("features");
    let mut files = Vec::new();
    feature_files(&features_dir, &mut files);

    files
        .iter()
        .flat_map(|file| runner::load(&features_dir, file, suite.ids_by_name))
        .filter(|s| filter.is_none_or(|f| s.id.contains(f) || s.name.contains(f)))
        .collect()
}

/// Runs `scenarios` with the named graphs in `graphs_dir` and collects the
/// outcomes. A panic counts as a failure.
fn run_scenarios(scenarios: &[runner::Scenario], graphs_dir: &Path) -> Results {
    // Panics are reported as scenario failures; keep their default output quiet.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {}));

    let mut results = Results::default();
    for scenario in scenarios {
        let tally = results.tallies.entry(category(&scenario.id)).or_default();
        match guarded(|| runner::run(scenario, graphs_dir)) {
            Outcome::Pass => tally.pass += 1,
            Outcome::Skip(reason) => {
                tally.skip += 1;
                *results.skips.entry(reason).or_default() += 1;
            }
            Outcome::Fail(reason) => {
                tally.fail += 1;
                results.failures.insert(scenario.id.clone(), reason);
            }
        }
    }

    std::panic::set_hook(default_hook);
    results
}

/// Prints the tally per category and in total, the skip reasons, and with
/// `verbose` every failure.
fn print_report(title: &str, results: &Results, verbose: bool) {
    let mut total = Tally::default();
    println!("\n{title} results");
    println!(
        "{:<40} {:>6} {:>6} {:>6}",
        "category", "pass", "fail", "skip"
    );
    for (category, t) in &results.tallies {
        println!("{category:<40} {:>6} {:>6} {:>6}", t.pass, t.fail, t.skip);
        total.pass += t.pass;
        total.fail += t.fail;
        total.skip += t.skip;
    }

    println!(
        "{:<40} {:>6} {:>6} {:>6}\n",
        "total", total.pass, total.fail, total.skip
    );

    for (reason, n) in &results.skips {
        println!("skipped {n}: {reason}");
    }

    if verbose {
        for (id, reason) in &results.failures {
            println!("FAIL {id}: {}", one_line(reason, 300));
        }
    }
}

/// Writes `failures` as the new known failures to `known_path`.
///
/// # Panics
///
/// Panics if the file cannot be written.
fn bless(suite: &Suite, failures: &BTreeMap<String, String>, known_path: &Path) {
    let prefix = suite.env_prefix;
    let mut text = format!(
        "# Known {} failures; see tests/{}.rs.\n\
         # Format: <feature>:<scenario line or name>[#<example row>] # <reason>\n\
         # Regenerate with: {prefix}_BLESS=1 cargo test --test {}\n",
        suite.title, suite.test_name, suite.test_name
    );
    for (id, reason) in failures {
        writeln!(text, "{id} # {}", one_line(reason, 160)).expect("writing to a String");
    }

    std::fs::write(known_path, text).expect("cannot write known_failures.txt");
    println!(
        "wrote {} known failures to {}",
        failures.len(),
        known_path.display()
    );
}

/// Compares `failures` with the known failures in `known_path` and prints
/// every difference.
///
/// Returns [`ExitCode::FAILURE`] if a scenario fails that is not known, or a
/// known failure now passes.
fn check_gate(suite: &Suite, failures: &BTreeMap<String, String>, known_path: &Path) -> ExitCode {
    let known = load_known_failures(known_path);
    let new: Vec<_> = failures.keys().filter(|id| !known.contains(*id)).collect();
    let fixed: Vec<_> = known
        .iter()
        .filter(|id| !failures.contains_key(*id))
        .collect();
    for id in &new {
        println!("NEW FAILURE {id}: {}", one_line(&failures[*id], 300));
    }

    for id in &fixed {
        println!("NOW PASSES {id} (remove it from known_failures.txt)");
    }

    if new.is_empty() && fixed.is_empty() {
        println!(
            "{} gate passed ({} known failures).",
            suite.title,
            known.len()
        );
        ExitCode::SUCCESS
    } else {
        println!(
            "{} gate failed: {} new failure(s), {} known failure(s) now pass. \
             Fix them, or rerun with {}_BLESS=1 after an intended change.",
            suite.title,
            new.len(),
            fixed.len(),
            suite.env_prefix
        );
        ExitCode::FAILURE
    }
}
